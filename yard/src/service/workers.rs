//! The worker listener: `yardd` accepts each worker's connection on
//! `[service] worker_listen`, checks its `register` and then routes the
//! worker's lines to its [`Connection`]. See `docs/design/worker.md`.
//!
//! The checks a peer passes before it is registered are in `register.rs`. A
//! registered worker's lines are at most [`MAX_LINE`] bytes, and one silent
//! for [`SILENCE`] is dropped.

use crate::StoreConfig;
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::dead_holds::Heard;
use super::drops::tcp_peer;
use super::lines::Deadline;
use super::{ServiceError, Shared, reserve_unfinished};
use crate::cli::live_ports;
use crate::dispatcher;
use crate::ports::clock::SystemClock;
use crate::ports::github::live::TokenCache;
use crate::ports::job_runner::JobKind;
use crate::ports::job_runner::remote::{Connection, RemoteJobRunner, WorkerSent};
use crate::ports::job_runner::split::check_of;

use crate::store::{REVIEW_WORKER, ReceiptAnswer, ReviewAnswer, Store, StoreError, TicketState};
use crate::types::TicketId;
use crate::update_helper::UpdateOrder;
use crate::worker::protocol::{GitCall, JobDirState, JobEntry, Message, UNKNOWN_BUILD};
use crate::worker::{key_kind, key_ticket};

pub(crate) mod clones;
mod register;
mod tokens;

#[cfg(test)]
pub(crate) use register::MAX_REGISTER;
pub(crate) use register::REGISTER_TIMEOUT;
#[cfg(test)]
use register::register_head;
use register::{Unregistered, read_message};
#[cfg(test)]
pub(crate) use tokens::expected_token;
pub(crate) use tokens::{TokenState, WARN_DAYS, check_tokens, token_state};

/// How long a failed reservation waits before it tries again.
const RESERVE_RETRY: Duration = Duration::from_secs(2);

/// The longest line from a registered worker. A `fetch` reply carries up to
/// 4 MiB, which is about 5.6 MiB as base64.
pub(crate) const MAX_LINE: u64 = 16 << 20;

/// How long a registered worker may stay silent. It sends a heartbeat every
/// 15 s.
pub(crate) const SILENCE: Duration = Duration::from_secs(45);

/// The most connections open at once that have not registered.
pub(crate) const MAX_UNREGISTERED: usize = 16;

/// What a peer whose token is not proven is told, whatever the reason.
pub(crate) const REFUSED: &str = "refused";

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

/// The listener and what it needs to accept and serve workers.
pub(crate) struct Listener {
    pub(crate) config: crate::config::Live,
    pub(crate) yard: PathBuf,
    pub(crate) shared: Arc<Shared>,
    /// How long a registered worker may send nothing before it is dropped.
    pub(crate) silence: Duration,
    /// How long a peer has to send its whole `register`: [`REGISTER_TIMEOUT`].
    pub(crate) register_timeout: Duration,
}

/// A connection's log store, receipt store and the guards its worker last named.
type Stores = (Option<Store>, Option<Store>, Option<Heard>);

impl Listener {
    /// Accept workers until the listener fails, one thread each. A
    /// connection over [`MAX_UNREGISTERED`] is closed unanswered.
    pub(crate) fn serve(self, listener: TcpListener) {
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
            let _cpu = me.shared.work.cpu_span("worker accept");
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
            let spawned = std::thread::Builder::new()
                .name("worker-link".to_string())
                .spawn(move || us.connection(stream, place));
            if let Err(error) = spawned {
                dropped(format!("no thread for its connection: {error}"));
            }
        }
    }

    fn connection(&self, stream: TcpStream, place: Unregistered) {
        // Waiting for a line takes no CPU, so a span may hold the read.
        let registration_cpu = self.shared.work.cpu_span("worker registration");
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
        let (host, proof, jobs, guards, pinned, tools, sent, update, worktrees) =
            match self.read_register(&mut reader) {
                Ok(Some(message)) => match self.check(&message) {
                    Ok((host, proof)) => match message {
                        Message::Register {
                            jobs,
                            guards,
                            pinned,
                            tools,
                            version,
                            build,
                            update,
                            worktrees,
                            ..
                        } => {
                            let sent = sent_of(version, &build, None);
                            (
                                host, proof, jobs, guards, pinned, tools, sent, update, worktrees,
                            )
                        }
                        _ => (
                            host,
                            proof,
                            Vec::new(),
                            None,
                            false,
                            None,
                            WorkerSent::default(),
                            None,
                            PathBuf::new(),
                        ),
                    },
                    Err(refusal) => {
                        let (named, configured) = match &message {
                            Message::Register { scope, .. } if scope.review => {
                                (format!("{peer} ({REVIEW_WORKER})"), true)
                            }
                            Message::Register { host, .. } => (
                                format!("{peer} ({host})"),
                                self.config.get().hosts.contains_key(host),
                            ),
                            _ => (peer.clone(), true),
                        };
                        if refusal.unknown_host || !configured {
                            self.shared.drops.note_key(
                                &named,
                                &refusal.detail,
                                &peer,
                                "unconfigured host",
                            );
                        } else {
                            dropped(&named, &refusal.detail);
                        }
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
        // the table, and closes it by this check.
        if let Some(check) = self.token_check(&proof) {
            connection.set_token_check(check);
        }
        let _pending = self.shared.workers.register_pending(&connection);
        // From the check that no worker is connected to the connection's
        // insertion, `yard host forget` waits: the stop list and the
        // forgotten-worktree scan are read after any forget that ran first,
        // and a forget that comes later sees this worker connected.
        let registration = self.shared.workers.registering(&host);
        let registering = registration
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
            #[cfg(test)]
            self.shared.workers.pause_after_token_use();
            expires_at = *at;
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
                (&host, &jobs, &worktrees),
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
        if !review && let Some(update) = update {
            self.shared.helpers.registered_install(&host, update);
        }
        let version = sent.version.clone();
        self.shared.workers.note_sent(&host, sent);
        self.keep_worker(|store| store.worker_registered(&host, &version));
        // Stores are kept only for this connection, including early lines.
        let mut stores: Stores = (None, None, named);
        drop(registering);
        // Lines read during the cleanup are taken now, each while the token
        // is live.
        for message in early {
            if connection
                .gated(|| {
                    if let Message::Capacity { test_threads, .. } = &message {
                        self.shared.workers.heard(&host, &message);
                        self.keep_worker_on(&mut stores.0, |store| {
                            store.worker_threads(&host, *test_threads)
                        });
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
        // Each way out says why in yardd's log (t-719): a line it cannot
        // read, silence, the worker's own close, or its token.
        drop(registration_cpu);
        loop {
            let _cpu = self.shared.work.cpu_span("worker message");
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
            if self.superseded_on(&proof, &host, &message, &mut stores.0) {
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

    /// Keep worker state using the connection's store, opening it on demand.
    fn keep_worker_on(
        &self,
        store: &mut Option<Store>,
        write: impl FnOnce(&Store) -> Result<(), StoreError>,
    ) {
        let result = self.connection_store(store).and_then(write);
        if let Err(error) = result {
            eprintln!("yardd: keeping a worker's state: {error}");
        }
    }

    fn connection_store<'a>(&self, store: &'a mut Option<Store>) -> Result<&'a Store, StoreError> {
        match store {
            Some(opened) => Ok(opened),
            empty @ None => Ok(empty.insert(Store::open_configured(
                &self.config.get(),
                Arc::new(SystemClock),
            )?)),
        }
    }

    /// Check a file token at each heartbeat without reopening the store.
    fn superseded_on(
        &self,
        proof: &Proof,
        host: &str,
        message: &Message,
        store: &mut Option<Store>,
    ) -> bool {
        *proof == Proof::File
            && matches!(message, Message::Heartbeat { .. })
            && self
                .connection_store(store)
                .and_then(|store| store.tokens_of(&format!("worker:{host}")))
                .is_ok_and(|rows| !rows.is_empty())
    }

    /// Drop `connection` from the registry and note when the worker went,
    /// under the registration lock.
    fn lost(&self, host: &str, connection: &Arc<Connection>) {
        let registration = self.shared.workers.registering(host);
        let _registering = registration
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
            Message::RoleCommand { id, command } if !review => {
                let server = super::server::Server {
                    config: self.config.clone(),
                    clock: Arc::new(SystemClock),
                    lanes: Arc::new(super::LiveLanes {
                        config: self.config.clone(),
                        yard: self.yard.clone(),
                        workers: self.shared.workers.clone(),
                        tokens: self.shared.tokens.clone(),
                        lane_tokens: super::tokens::LaneTokens::default(),
                    }),
                    shared: self.shared.clone(),
                    request_timeout: super::server::REQUEST_TIMEOUT,
                    response_timeout: super::server::RESPONSE_TIMEOUT,
                };
                let connection = connection.clone();
                let host = host.to_string();
                std::thread::spawn(move || {
                    let _cpu = server.shared.work.cpu_span("relayed role command");
                    let (response, read_job) = server.answer_relay(&host, &connection, &command);
                    if connection
                        .send(&Message::RoleCommandReply { id, response })
                        .is_ok()
                    {
                        server.delivered(read_job);
                    }
                });
            }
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
                if !review {
                    let config = self.config.get();
                    // The host's guards and the builds waiting on memory or
                    // disk read this reading until the next. yard.toml's
                    // `clear_below_gb` for the host wins over the worker's.
                    if let Some(gauges) = gauges {
                        let gauges = crate::config::clear_below_applied(&config, host, gauges);
                        self.shared.slots(host).set_gauges(Some(gauges));
                    }
                    super::dead_holds::beat(&config, &self.shared, host, guards, log_store, named);
                }
            }
            Message::LogAppend { job, from, events } => {
                match self.log_append(log_store, host, &job, from, &events) {
                    Ok(Some((next, closed))) => {
                        let _ = connection.send(&Message::LogNext {
                            job,
                            next,
                            closed,
                            refused: false,
                        });
                    }
                    Ok(None) => {
                        eprintln!(
                            "yardd: storing {host}'s session log of {job}: {job} did not run on {host}"
                        );
                        let _ = connection.send(&Message::LogNext {
                            job,
                            next: 0,
                            closed: false,
                            refused: true,
                        });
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
                    self.keep_worker_on(log_store, |store| {
                        store.worker_threads(host, *test_threads)
                    });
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
                    let applied = self.connection_store(log_store).and_then(|store| {
                        dispatcher::apply_caps(store, &self.config.get(), &self.shared, host)
                    });
                    if let Err(error) = applied {
                        eprintln!("yardd: reading {host}'s caps: {error}");
                    }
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
    ) -> Result<Option<(u64, bool)>, String> {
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
            return Ok(None);
        }
        let stored = match events.is_empty() {
            true => store.log_next(job),
            false => store.log_append(job, from, events),
        };
        let closed = stored.and_then(|next| Ok((next, store.job_ticket_closed(job)?)));
        closed.map(Some).map_err(|e| e.to_string())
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
            // An activation belongs to no ticket: its engine
            // ends it, at its limit or on a stop, so a register never stops
            // it for ticket 0. Nor a helper job, which the engine stops with
            // its activation.
            if matches!(
                key_kind(&job.key),
                Some(JobKind::Activation | JobKind::Helper)
            ) {
                continue;
            }
            // A check's test job, rerun and base run have no row of their own:
            // the check's says where they belong.
            let owner = check_of(&job.key);
            let ticket = key_ticket(owner).and_then(|ticket| ticket.parse::<TicketId>().ok());
            let keep = match ticket {
                Some(ticket) => match store.ticket(ticket) {
                    Ok(row) => {
                        let placed = store.placed_on(ticket)?;
                        let cross_host_check = if key_kind(owner) == Some(JobKind::Check)
                            && store.job_host(owner)?.as_deref() == Some(host)
                        {
                            let check = store
                                .jobs(ticket)?
                                .into_iter()
                                .find(|row| row.key == owner && row.state.is_none());
                            match check {
                                Some(check) => store.runs(ticket)?.iter().any(|run| {
                                    run.id == check.run
                                        && placed.as_deref() == Some(run.host.as_str())
                                }),
                                None => false,
                            }
                        } else {
                            false
                        };
                        row.state == TicketState::Open
                            && !closing.contains(&ticket)
                            && (placed.as_deref() == Some(host) || cross_host_check)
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
    /// once it is in place. Worktrees of pending or running jobs are left
    /// for a later registration. A removal error is logged and retried later;
    /// it does not prevent this worker from connecting.
    ///
    /// Each order and each line is under the connection's gate, as once it
    /// is in the table: a token revoked or expired meanwhile ends the
    /// registration, and a worker that registered with the file is closed at
    /// its heartbeat once a token is issued.
    fn clean_forgotten(
        &self,
        registration: (&str, &[JobEntry], &std::path::Path),
        connection: &Connection,
        reader: &mut impl BufRead,
        expires_at: Option<i64>,
        proof: &Proof,
        named: &mut Option<Heard>,
    ) -> Result<Vec<Message>, String> {
        let (host, jobs, worktrees) = registration;
        let dead = || "the worker's token is no longer live".to_string();
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))
            .map_err(|e| e.to_string())?;
        let (tickets, checked) =
            super::hosts::left_on(&store, &self.config.get(), host).map_err(|e| e.to_string())?;
        let mut early = Vec::new();
        let mut beats_store = None;
        for ticket in tickets {
            if jobs.iter().any(|job| {
                matches!(job.state, JobDirState::Pending | JobDirState::Running)
                    && key_ticket(check_of(&job.key)).and_then(|key| key.parse::<TicketId>().ok())
                        == Some(ticket)
            }) {
                continue;
            }
            let repo = store.ticket(ticket).map_err(|e| e.to_string())?.repo;
            let root = worktrees.join(&repo);
            // A returned ticket keeps its worktree here: its scratch
            // checkout alone goes.
            let call = match checked.contains(&ticket)
                && super::hosts::keeps_worktree_on(&store, ticket, host)
                    .map_err(|e| e.to_string())?
            {
                true => GitCall::RemoveScratchCheckout { repo },
                false => GitCall::RemoveWorktree { repo },
            };
            let path = root.join(match &call {
                GitCall::RemoveScratchCheckout { .. } => format!("{ticket}-check"),
                _ => ticket.to_string(),
            });
            let scratch = root.join(format!("{ticket}-check"));
            let id = connection.next_id();
            let call = Message::Git {
                id,
                ticket,
                base_branch: "main".to_string(),
                reopens: 0,
                call,
                token: None,
            };
            connection
                .gated(|| connection.send(&call))
                .ok_or_else(dead)?
                .map_err(|e| e.to_string())?;
            let mut removed = true;
            loop {
                let message = match read_message(reader, MAX_LINE).map_err(|e| e.to_string())? {
                    None => return Err("the worker closed the connection".to_string()),
                    Some(message) => message,
                };
                if self.superseded_on(proof, host, &message, &mut beats_store) {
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
                                let config = self.config.get();
                                // As the main loop does: the worker's first
                                // reading often comes now, and the host takes
                                // no work until it is read.
                                if let Some(gauges) = gauges {
                                    let gauges =
                                        crate::config::clear_below_applied(&config, host, gauges);
                                    self.shared.slots(host).set_gauges(Some(gauges));
                                }
                                // And its guards, so the hold of one that
                                // ends meanwhile is freed at this heartbeat or
                                // the next.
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
                            Message::Error { id: got, error } if got == id => {
                                eprintln!(
                                    "{}",
                                    removal_error(ticket, &path, &scratch, host, &error.message)
                                );
                                removed = false;
                                Ok(true)
                            }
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
            if removed {
                super::hosts::note_removed(&store, &checked, ticket, host)
                    .map_err(|e| e.to_string())?;
            }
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

/// The operator needs the ticket and both possible paths to find a failure.
fn removal_error(
    ticket: TicketId,
    path: &std::path::Path,
    scratch: &std::path::Path,
    host: &str,
    error: &str,
) -> String {
    format!(
        "yardd: removing {ticket}'s worktree {} (scratch {}) on {host}: {error}",
        path.display(),
        scratch.display()
    )
}

#[cfg(test)]
mod tests;
