//! The checks that guard the worker port: how a new connection's `register`
//! is read, proven and refused, the place an unproven one holds, and whether
//! a proven token still counts. Edit this to change what a peer must send or
//! prove, or what it is told when refused; what makes a token usable is in
//! `tokens.rs`, and serving a registered worker is in `workers.rs`.
//!
//! Until `register` proves a token the peer is anyone on the network: yardd
//! reads at most [`MAX_REGISTER`] bytes of its line before the token is
//! proven, the line must arrive within
//! [`REGISTER_TIMEOUT`], at most [`MAX_UNREGISTERED`](super::MAX_UNREGISTERED)
//! such connections are open at once, and a refusal says only `refused`.

use std::io::{BufRead, BufReader, Read};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::tokens::{expected_token, same, token_live};
use super::{Listener, MAX_LINE, Proof, Unread, sent_of};
use crate::ports::clock::SystemClock;
use crate::ports::job_runner::remote::TokenLive;
use crate::service::lines::{Deadline, read_line_max};
use crate::store::{REVIEW_WORKER, Store, StoreError};
use crate::update_helper::UpdateOrder;
use crate::worker::protocol::{BUILD, Message, UNKNOWN_BUILD, VERSION};

/// The most yardd reads of the first line before its token is checked. A
/// `register` lists every job dir the worker holds, so a busy host's line
/// passes this (t-538): `jobs` comes last, and when the line is longer its
/// first `MAX_REGISTER` bytes must hold everything before `jobs` and prove
/// the token. Only then is the rest read, at most [`MAX_LINE`] in all.
pub const MAX_REGISTER: u64 = 64 * 1024;

/// How long a peer has to send its whole `register`.
pub const REGISTER_TIMEOUT: Duration = Duration::from_secs(5);

/// Why a `register` was refused: `detail` goes to yardd's log, and to the
/// peer only once it has proven its token.
pub(super) struct Refusal {
    pub(super) detail: String,
    pub(super) proven: bool,
    /// For a worker of another build: what brings its host to yardd's.
    pub(super) update: Option<UpdateOrder>,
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
pub(super) struct Unregistered {
    pub(super) open: Arc<AtomicUsize>,
    pub(super) stream: Option<TcpStream>,
}

impl Unregistered {
    /// The peer registered: give the place up and keep the connection.
    pub(super) fn registered(mut self) {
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

impl Listener {
    /// The first line, which should be a `register`; `None` at the end of
    /// the stream. A line over [`MAX_REGISTER`] is read whole only once the
    /// part before its `jobs` proves the token, and [`check`](Self::check)
    /// then checks the whole line as it does a short one.
    pub(super) fn read_register(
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

    /// The host a `register` proves and how, or why it is refused. A lane
    /// host's worker proves a live `worker:<host>` token from the tokens
    /// table; while the store holds no row of that identity, the token in
    /// the file `[hosts.<name>] worker_token` names is taken instead
    /// (identities.md, amendment 2026-12-06).
    pub(super) fn check(&self, message: &Message) -> Result<(String, Proof), Refusal> {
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
        let hash = crate::service::actor::hash(token);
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
        let hash = crate::service::actor::hash(token);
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
    pub(super) fn token_check(&self, proof: &Proof) -> Option<TokenLive> {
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
    pub(super) fn superseded(&self, proof: &Proof, host: &str, message: &Message) -> bool {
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
}

/// What a `register` line cut short in its `jobs` says before them: the
/// `register` with no jobs, or `None` when `prefix` is not that. `jobs` is
/// the last field a worker writes, and `,"jobs":[` cannot occur inside a
/// JSON string, whose quotes are escaped.
pub(super) fn register_head(prefix: &[u8]) -> Option<Message> {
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
pub(super) fn read_message(
    reader: &mut impl BufRead,
    max: u64,
) -> std::io::Result<Option<Message>> {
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
