//! The worker listener: `yardd` accepts each worker's connection on
//! `[service] worker_listen`, checks its `register` and then routes the
//! worker's lines to its [`Connection`]. See `docs/design/worker.md`.
//!
//! Until `register` proves a token the peer is anyone on the network: its
//! line is at most [`MAX_REGISTER`] bytes and must arrive within
//! [`REGISTER_TIMEOUT`], at most [`MAX_UNREGISTERED`] such connections are
//! open at once, and a refusal says only `refused`. A registered worker's
//! lines are at most [`MAX_LINE`] bytes, and one silent for [`SILENCE`] is
//! dropped.

use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::lines::{Deadline, read_line_max};
use super::{ServiceError, Shared, reserve_unfinished};
use crate::cli::live_ports;
use crate::config::Config;
use crate::dispatcher;
use crate::ports::clock::SystemClock;
use crate::ports::github::live::TokenCache;
use crate::ports::job_runner::remote::{Connection, RemoteJobRunner};
use crate::ports::job_runner::{JobHandle, JobKind};

use crate::store::{REVIEW_WORKER, ReceiptAnswer, ReviewAnswer, Store, StoreError, TicketState};
use crate::types::TicketId;
use crate::worker::protocol::{GitCall, JobDirState, JobEntry, Message, VERSION};
use crate::worker::{key_kind, key_ticket};

/// How long a failed reservation waits before it tries again.
const RESERVE_RETRY: Duration = Duration::from_secs(2);

/// The longest first line, before its token is checked. A `register` lists
/// the worker's job dirs; 64 KiB holds over a thousand.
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

/// Check every host's worker token file, as yardd starts.
pub fn check_tokens(config: &Config) -> Result<(), String> {
    for (name, host) in &config.hosts {
        if let Some(path) = &host.worker_token {
            expected_token(path).map_err(|e| format!("host {name}: {e}"))?;
        }
    }
    Ok(())
}

/// Why a `register` was refused: `detail` goes to yardd's log, and to the
/// peer only once it has proven its token.
struct Refusal {
    detail: String,
    proven: bool,
}

impl Refusal {
    fn unproven(detail: String) -> Refusal {
        Refusal {
            detail,
            proven: false,
        }
    }

    fn proven(detail: String) -> Refusal {
        Refusal {
            detail,
            proven: true,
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
    pub config: Config,
    pub yard: PathBuf,
    pub shared: Arc<Shared>,
    /// How long a registered worker may send nothing before it is dropped.
    pub silence: Duration,
}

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
            if unregistered.fetch_add(1, Ordering::SeqCst) >= MAX_UNREGISTERED {
                unregistered.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let Ok(clone) = stream.try_clone() else {
                unregistered.fetch_sub(1, Ordering::SeqCst);
                continue;
            };
            let place = Unregistered {
                open: unregistered.clone(),
                stream: Some(clone),
            };
            let me = me.clone();
            // No thread for it: the closure drops with its place and the
            // connection, and the loop goes on.
            let spawned = std::thread::Builder::new().spawn(move || me.connection(stream, place));
            if let Err(error) = spawned {
                eprintln!("yardd: worker connection: {error}");
            }
        }
    }

    fn connection(&self, stream: TcpStream, place: Unregistered) {
        let Ok(writer) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(Deadline {
            stream: &stream,
            until: Some(Instant::now() + REGISTER_TIMEOUT),
        });
        // The place is held until the token is proven or the peer is
        // refused and closed.
        let mut review_hash = None;
        let (host, jobs, pinned, tools) = match read_message(&mut reader, MAX_REGISTER) {
            Ok(Some(message)) => match self.check(&message) {
                Ok(host) => match message {
                    Message::Register {
                        jobs,
                        token,
                        pinned,
                        tools,
                        ..
                    } => {
                        if host == REVIEW_WORKER {
                            review_hash = Some(super::actor::hash(&token));
                        }
                        (host, jobs, pinned, tools)
                    }
                    _ => (host, Vec::new(), false, None),
                },
                Err(refusal) => {
                    eprintln!("yardd: refused a worker: {}", refusal.detail);
                    let reason = match refusal.proven {
                        true => refusal.detail,
                        false => REFUSED.to_string(),
                    };
                    let connection = Connection::new("", writer);
                    let _ = connection.send(&Message::Refused { reason });
                    connection.close();
                    return;
                }
            },
            _ => return,
        };
        place.registered();
        reader.get_mut().until = None;
        if stream.set_read_timeout(Some(self.silence)).is_err() {
            return;
        }
        let connection = Arc::new(Connection::new(&host, writer));
        // The deployer sends a worker that registers behind the newest deploy.
        connection.set_tools(pinned, tools);
        let refuse = |reason: String| {
            let _ = connection.send(&Message::Refused { reason });
            connection.close();
        };
        // From the check that no worker is connected to the connection's
        // insertion, `yard host forget` waits: the stop list and the
        // forgotten-worktree scan are read after any forget that ran first,
        // and a forget that comes later sees this worker connected.
        let registering = self.shared.workers.registering();
        if self.shared.workers.get(&host).is_some() {
            return refuse(format!("a worker for {host} is already connected"));
        }
        // The review worker holds no lane's work: no ticket is placed on
        // it, it has no build slots and no worktrees to forget, and a pass
        // that waits on one of its jobs ends that job when it must.
        let review = host == REVIEW_WORKER;
        let stop = match review {
            true => Ok(Vec::new()),
            false => self.stop_list(&host, &jobs),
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
            lease_secs: self.config.service.worker_lease_secs,
            stop,
        };
        if connection.send(&registered).is_err() {
            connection.close();
            return;
        }
        self.shared.workers.ack(&host);
        // Before the connection is anyone's to call through.
        let early = match review {
            true => Ok(Vec::new()),
            false => self.clean_forgotten(&host, &connection, &mut reader),
        };
        let early = match early {
            Ok(early) => early,
            Err(error) => {
                eprintln!("yardd: removing {host}'s forgotten worktrees: {error}");
                connection.close();
                return;
            }
        };
        // Before the connection is anyone's to call through: the job slots of
        // what the worker holds, so no job is admitted beside one it runs.
        if let Err(error) = self.hold_jobs(&host, &jobs) {
            eprintln!("yardd: holding {host}'s job slots: {error}");
            return refuse(format!("yardd could not read its store: {error}"));
        }
        if !self.shared.workers.insert(connection.clone()) {
            return refuse(format!("a worker for {host} is already connected"));
        }
        drop(registering);
        for message in early {
            connection.receive(message);
        }
        if !review {
            self.apply_ceiling(&host);
            self.reserve(&host, connection.clone(), jobs);
        }
        // Opened at the first `log.append`, and kept for the connection.
        let mut log_store: Option<Store> = None;
        // Opened at the review worker's first answer, and kept for the
        // connection: what its receipts are written to.
        let mut receipt_store: Option<Store> = None;
        loop {
            let read = read_message(&mut reader, MAX_LINE);
            // The review worker's token is checked at register and again at
            // every message after it: a token revoked while the connection
            // and a job are live ends the connection, and what the worker
            // sent after the revoke is dropped, so it never counts.
            if let (Some(hash), Ok(Some(_))) = (&review_hash, &read)
                && let Err(refusal) = self.review_token_live(hash)
            {
                eprintln!("yardd: dropping the review worker: {}", refusal.detail);
                refuse("the review worker's token is no longer live".to_string());
                break;
            }
            match read {
                Ok(Some(Message::Heartbeat { seq, gauges, .. })) => {
                    if connection.send(&Message::HeartbeatAck { seq }).is_ok() {
                        self.shared.workers.ack(&host);
                    }
                    // The host's guards and the builds waiting on memory or
                    // disk read this reading until the next.
                    if gauges.is_some() && !review {
                        self.shared.slots(&host).set_gauges(gauges);
                    }
                }
                Ok(Some(Message::LogAppend { job, from, events })) => {
                    match self.log_append(&mut log_store, &host, &job, from, &events) {
                        Ok(next) => {
                            let _ = connection.send(&Message::LogNext { job, next });
                        }
                        Err(error) => {
                            eprintln!("yardd: storing {host}'s session log of {job}: {error}")
                        }
                    }
                }
                Ok(Some(message)) => {
                    let capacity = matches!(message, Message::Capacity { .. });
                    // Before the answer reaches the call that waits on it, so
                    // a start that returns has its receipt written.
                    if review {
                        self.receipt(&mut receipt_store, &connection, &message);
                    }
                    connection.receive(message);
                    if capacity && !review {
                        self.apply_ceiling(&host);
                    }
                    // The review worker's job cap is known now.
                    if capacity && review {
                        crate::dispatcher::apply_review_job_cap(&self.shared);
                    }
                }
                Ok(None) | Err(_) => break,
            }
        }
        self.shared.workers.remove(&connection);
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
            match Store::open_configured(&self.config, Arc::new(SystemClock)) {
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
    /// so it may write the log of a review side job only.
    fn log_append(
        &self,
        store: &mut Option<Store>,
        host: &str,
        job: &str,
        from: u64,
        events: &[serde_json::Value],
    ) -> Result<u64, String> {
        if store.is_none() {
            let opened = Store::open_configured(&self.config, Arc::new(SystemClock))
                .map_err(|e| e.to_string())?;
            *store = Some(opened);
        }
        let Some(store) = store.as_ref() else {
            return Err("no store".to_string());
        };
        let kind = key_kind(job).ok_or_else(|| format!("{job} is not a job's key"))?;
        let review_side = matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify);
        let ran_on = store.job_host(job).map_err(|e| e.to_string())?;
        let theirs = match (host == REVIEW_WORKER, ran_on) {
            (true, _) => review_side,
            (false, Some(ran_on)) => ran_on == host,
            // An activation runs on `[service] host`; any other job the
            // store does not know is not this worker's to write.
            (false, None) => kind == JobKind::Activation && host == self.config.service.host,
        };
        if !theirs {
            return Err(format!("{job} did not run on {host}"));
        }
        let stored = match events.is_empty() {
            true => store.log_next(job),
            false => store.log_append(job, from, events),
        };
        stored.map_err(|e| e.to_string())
    }

    /// The keys of `jobs`, as a `register` lists them, that the worker must
    /// stop before it serves a call: each `running` or `pending` one whose
    /// ticket is closed, is being closed, or is not placed on `host` (a
    /// ticket `yard host forget` took from it is placed nowhere).
    fn stop_list(&self, host: &str, jobs: &[JobEntry]) -> Result<Vec<String>, StoreError> {
        let store = Store::open_configured(&self.config, Arc::new(SystemClock))?;
        let closing = store.close_requested()?;
        let mut stop = Vec::new();
        for job in jobs {
            if !matches!(job.state, JobDirState::Running | JobDirState::Pending) {
                continue;
            }
            // An activation belongs to no ticket: the engine ends it, at its
            // limit or on a stop, so a register never stops it for ticket 0.
            if key_kind(&job.key) == Some(JobKind::Activation) {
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
    /// `host` and each that `yard ticket mark` moved off it, each answered before the next, ahead of any other call. A
    /// heartbeat is acked; any other line is returned, for the connection
    /// once it is in place. A failed removal ends the registration, so the
    /// worker connects again and the removal is retried: the connection is
    /// not anyone's to call through while a forgotten worktree remains.
    fn clean_forgotten(
        &self,
        host: &str,
        connection: &Connection,
        reader: &mut impl BufRead,
    ) -> Result<Vec<Message>, String> {
        let store = Store::open_configured(&self.config, Arc::new(SystemClock))
            .map_err(|e| e.to_string())?;
        let mut tickets = super::hosts::forgotten_on(&store, host).map_err(|e| e.to_string())?;
        for ticket in super::hosts::moved_from(&store, host).map_err(|e| e.to_string())? {
            if !tickets.contains(&ticket) {
                tickets.push(ticket);
            }
        }
        let mut early = Vec::new();
        for ticket in tickets {
            let repo = store.ticket(ticket).map_err(|e| e.to_string())?.repo;
            let id = connection.next_id();
            let call = Message::Git {
                id,
                ticket,
                base_branch: "main".to_string(),
                call: GitCall::RemoveWorktree { repo },
                token: None,
            };
            connection.send(&call).map_err(|e| e.to_string())?;
            loop {
                match read_message(reader, MAX_LINE).map_err(|e| e.to_string())? {
                    None => return Err("the worker closed the connection".to_string()),
                    Some(Message::Heartbeat { seq, .. }) => {
                        connection
                            .send(&Message::HeartbeatAck { seq })
                            .map_err(|e| e.to_string())?;
                        self.shared.workers.ack(host);
                    }
                    Some(Message::Reply { id: got, .. }) if got == id => break,
                    Some(Message::Error { id: got, error }) if got == id => {
                        return Err(format!(
                            "removing forgotten {ticket}'s worktree on {host}: {}",
                            error.message
                        ));
                    }
                    Some(other) => early.push(other),
                }
            }
        }
        Ok(early)
    }

    /// Set the host's build slots to its caps now that its worker's ceiling
    /// changed, so builds already waiting or starting before the next tick
    /// see the new cap.
    fn apply_ceiling(&self, host: &str) {
        let applied = Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| dispatcher::apply_caps(&store, &self.config, &self.shared, host));
        if let Err(error) = applied {
            eprintln!("yardd: reading {host}'s caps: {error}");
        }
    }

    /// The host a `register` proves, or why it is refused.
    fn check(&self, message: &Message) -> Result<String, Refusal> {
        let Message::Register {
            host,
            token,
            version,
            scope,
            ..
        } = message
        else {
            return Err(Refusal::unproven(format!(
                "the first line was not register: {message:?}"
            )));
        };
        if scope.review {
            return self.check_review(token, version);
        }
        let configured = self.config.hosts.get(host);
        let Some(path) = configured.and_then(|host| host.worker_token.as_ref()) else {
            return Err(Refusal::unproven(format!(
                "host {host} has no worker_token in yard.toml"
            )));
        };
        let expected = expected_token(path).map_err(Refusal::unproven)?;
        if !same(expected.as_bytes(), token.as_bytes()) {
            return Err(Refusal::unproven(format!("wrong token for host {host}")));
        }
        if version != VERSION {
            return Err(Refusal::proven(format!(
                "worker version {version} is not yardd's {VERSION}"
            )));
        }
        Ok(host.clone())
    }

    /// The review worker's `register` (identities.md ticket 6): its token
    /// is a store token of [`REVIEW_WORKER`] with `scope.review`, and it is
    /// taken only once `yard review trust-on` has run. It connects as the
    /// host [`REVIEW_WORKER`].
    fn check_review(&self, token: &str, version: &str) -> Result<String, Refusal> {
        self.review_token_live(&super::actor::hash(token))?;
        if version != VERSION {
            return Err(Refusal::proven(format!(
                "worker version {version} is not yardd's {VERSION}"
            )));
        }
        let store = Store::open_configured(&self.config, Arc::new(SystemClock))
            .map_err(|error| Refusal::unproven(format!("reading the store: {error}")))?;
        if !store
            .review_trusted()
            .map_err(|e| Refusal::proven(e.to_string()))?
        {
            return Err(Refusal::proven(
                "review trust is off: run `yard review trust-on` first".to_string(),
            ));
        }
        Ok(REVIEW_WORKER.to_string())
    }

    /// Whether the store still holds the live review-scope token of
    /// [`REVIEW_WORKER`] with this hash: not revoked, not expired.
    fn review_token_live(&self, hash: &str) -> Result<(), Refusal> {
        let store = Store::open_configured(&self.config, Arc::new(SystemClock))
            .map_err(|error| Refusal::unproven(format!("reading the store: {error}")))?;
        let held = store
            .token_by_hash(hash)
            .map_err(|error| Refusal::unproven(format!("reading the store: {error}")))?;
        let now = store.now();
        let Some(held) = held.filter(|held| held.live(now)) else {
            return Err(Refusal::unproven("no live review worker token".to_string()));
        };
        if held.identity != REVIEW_WORKER || held.scope["review"] != true {
            return Err(Refusal::unproven(format!(
                "the token of {} has no review scope",
                held.identity
            )));
        }
        Ok(())
    }

    /// On every registration of `host`, which lists its jobs as `listed`:
    /// settle the job slots of launches whose call failed with the connection
    /// (a job the worker lists is a job and keeps its slot; one it does not
    /// list never started), and, for the review worker, hold a slot for each
    /// unfinished job sent to it that it lists, running or pending, as
    /// `reserve_unfinished` does for a lane host's own. Nothing is admitted
    /// on the review worker before this, since no call goes through the
    /// connection until it is inserted (worker.md section 6a).
    fn hold_jobs(&self, host: &str, listed: &[JobEntry]) -> Result<(), ServiceError> {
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
            return Ok(());
        }
        let store = Store::open_configured(&self.config, Arc::new(SystemClock))?;
        for job in store.unfinished_review_jobs()? {
            let Some(entry) = listed.iter().find(|entry| entry.key == job.key) else {
                continue;
            };
            if !super::gate::takes_a_job(job.kind) || entry.state == JobDirState::Lost {
                continue;
            }
            let handle = (!pending(entry)).then(|| JobHandle(job.key.clone()));
            slots.reserve_job(
                &job.key,
                handle.as_ref(),
                super::gate::job_ask_of(&store, job.ticket)?,
            );
        }
        Ok(())
    }

    /// On a host's first registration, hold its unfinished jobs' build slots
    /// as its `register` listed them, then let passes launch there. Runs on its own
    /// thread: its calls need this connection's reader running. A failure is
    /// retried while `connection` lives; a new connection starts it again.
    fn reserve(&self, host: &str, connection: Arc<Connection>, listed: Vec<JobEntry>) {
        if !self.shared.lock().awaiting.contains(host) {
            return;
        }
        let (config, yard) = (self.config.clone(), self.yard.clone());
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
                reserve_unfinished(&store, &config, &host, &shared, &jobs, Some(&listed))
            };
            let what = format!("reserving jobs on {host}");
            if retry_while(|| connection.alive(), RESERVE_RETRY, &what, attempt) {
                shared.lock().awaiting.remove(&host);
            }
        });
    }
}

/// Read one message of at most `max` bytes; `None` at the end of the
/// stream.
fn read_message(reader: &mut impl BufRead, max: u64) -> std::io::Result<Option<Message>> {
    let line = read_line_max(reader, max)?;
    if line.is_empty() {
        return Ok(None);
    }
    serde_json::from_str(&line)
        .map(Some)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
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
    use std::cell::Cell;
    use std::io::{Read, Write};

    const TOKEN: &str = "a-worker-token-of-thirty-two-byt";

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
        let dir = std::env::temp_dir().join(format!("yard-listen-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let config = config(&dir, &addr, token);
        let listener = Listener {
            config,
            yard: PathBuf::from("yard"),
            shared: Arc::new(Shared::new(1)),

            silence: SILENCE,
        };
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
                "backup_keep = 24\n",
                &format!("backup_keep = 24\nworker_listen = \"{listen}\"\n"),
                1,
            );
        Config::parse(&text, dir).unwrap()
    }

    /// Send a `register` for `host` with `token` and return yardd's answer
    /// line.
    fn register(addr: &str, host: &str, token: &str) -> String {
        let mut stream = connect(addr);
        let message = Message::Register {
            host: host.to_string(),
            token: token.to_string(),
            version: VERSION.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("worktrees"),
            jobs: Vec::new(),
            pinned: false,
            tools: None,
            scope: Default::default(),
        };
        stream.write_all(message.line().as_bytes()).unwrap();
        reply(&mut BufReader::new(stream), "answer to the register")
    }

    /// A register that lists `keys` as running jobs: the keys the answer
    /// tells the worker to stop.
    fn stopped_of(name: &str, keys: &[&str]) -> Vec<String> {
        let (dir, addr) = listening(name, TOKEN);
        let message = Message::Register {
            host: "lane-host".to_string(),
            token: TOKEN.to_string(),
            version: VERSION.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("worktrees"),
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
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("review"),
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

        let dir = std::env::temp_dir().join(format!("yard-listen-{}-review", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        crate::testing::remove_at_exit(&dir);
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let shared = Arc::new(Shared::new(1));
        let listener = Listener {
            config: config(&dir, &addr, TOKEN),
            yard: PathBuf::from("yard"),
            shared: shared.clone(),
            silence: SILENCE,
        };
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
        let dir =
            std::env::temp_dir().join(format!("yard-listen-{}-review-jobs", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let shared = Arc::new(Shared::new(1));
        let listener = Listener {
            config: config(&dir, &addr, TOKEN),
            yard: PathBuf::from("yard"),
            shared: shared.clone(),
            silence: SILENCE,
        };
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
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("review"),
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
        let dir = std::env::temp_dir().join(format!("yard-listen-{}-revoked", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let shared = Arc::new(Shared::new(1));
        let listener = Listener {
            config: config(&dir, &addr, TOKEN),
            yard: PathBuf::from("yard"),
            shared: shared.clone(),
            silence: SILENCE,
        };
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
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("review"),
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
    fn a_register_stops_a_job_of_no_ticket_but_not_a_running_activation() {
        let stop = stopped_of(
            "activation-keep",
            &["t-0-activation-1000-9", "t-0-build-1000-1"],
        );
        assert_eq!(stop, ["t-0-build-1000-1"]);
    }

    #[test]
    fn a_worker_that_registers_closes_its_hosts_build_slots_until_its_capacity() {
        let dir = std::env::temp_dir().join(format!("yard-listen-{}-slots", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let shared = Arc::new(Shared::new(1));
        shared.slots("lane-host").set_cap(1);
        let listener = Listener {
            config: config(&dir, &addr, TOKEN),
            yard: PathBuf::from("yard"),
            shared: shared.clone(),
            silence: SILENCE,
        };
        std::thread::spawn(move || listener.serve(tcp));
        // The answer comes after the slots close, so the cap is 0 by now.
        let answer = register(&addr, "lane-host", TOKEN);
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
        let known = register(&addr, "lane-host", "a-wrong-token");
        let unknown = register(&addr, "no-such-host", "a-wrong-token");
        assert_eq!(known, "{\"type\":\"refused\",\"reason\":\"refused\"}\n");
        assert_eq!(known, unknown);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_or_short_token_file_accepts_no_token() {
        let (dir, addr) = listening("empty-token", "\n");
        let answer = register(&addr, "lane-host", "");
        assert_eq!(answer, "{\"type\":\"refused\",\"reason\":\"refused\"}\n");
        let short = config(&dir, "127.0.0.1:1", "short\n");
        let error = check_tokens(&short).unwrap_err();
        assert!(error.contains("at least 32"), "{error}");
        let long = config(&dir, "127.0.0.1:1", &format!("{TOKEN}\n"));
        assert_eq!(check_tokens(&long), Ok(()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn peers_whose_token_is_being_checked_still_count_against_the_cap() {
        let dir = std::env::temp_dir().join(format!("yard-listen-{}-fifo", std::process::id()));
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
        let listener = Listener {
            config,
            yard: PathBuf::from("yard"),
            shared: Arc::new(Shared::new(1)),

            silence: SILENCE,
        };
        let open = Arc::new(AtomicUsize::new(0));
        let counting = open.clone();
        std::thread::spawn(move || listener.serve_counting(tcp, counting));
        let message = Message::Register {
            host: "lane-host".to_string(),
            token: TOKEN.to_string(),
            version: VERSION.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("worktrees"),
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
    fn idle_peers_are_capped_and_closed_once_the_register_time_is_up() {
        let (dir, addr, open) = listening_counted("idle", TOKEN);
        let idle: Vec<TcpStream> = (0..MAX_UNREGISTERED)
            .map(|_| TcpStream::connect(&addr).unwrap())
            .collect();
        // Let the listener take every idle one before the next arrives.
        wait_until("the listener to take a place for every idle peer", || {
            open.load(Ordering::SeqCst) == MAX_UNREGISTERED
        });
        let started = Instant::now();
        let mut over = TcpStream::connect(&addr).unwrap();
        over.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut byte = [0_u8; 1];
        assert!(matches!(over.read(&mut byte), Ok(0) | Err(_)));
        assert!(started.elapsed() < Duration::from_secs(2));
        for mut stream in idle {
            stream.set_read_timeout(Some(REGISTER_TIMEOUT * 2)).unwrap();
            assert_eq!(stream.read(&mut byte).unwrap(), 0);
        }
        assert!(started.elapsed() < REGISTER_TIMEOUT + Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&dir);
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
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("review"),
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

        let dir = std::env::temp_dir().join(format!("yard-listen-{}-receipts", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let mut config = config(&dir, &addr, TOKEN);
        config.jobs.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let shared = Arc::new(Shared::new(1));
        let listener = Listener {
            config: config.clone(),
            yard: PathBuf::from("yard"),
            shared: shared.clone(),
            silence: SILENCE,
        };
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
            command: None,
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
                state: JobState::Succeeded,
                exit: "0".to_string(),
                log: "text".to_string(),
                tokens: None,
                usage: Default::default(),
                output: JobOutput::Review {
                    findings: Vec::new(),
                },
                files: Vec::new(),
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
