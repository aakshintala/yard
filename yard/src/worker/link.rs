//! The worker's connection to its runner, and asking yardd for tokens.

use std::io::{BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::ports::PortError;
use protocol::{Ended, Message};

use super::*;

/// The worker's connection to its runner: one per connection to yardd, so
/// a call the runner holds belongs to the yardd connection that sent it.
pub(super) struct Link {
    pub(super) writer: Mutex<UnixStream>,
    pub(super) next: AtomicU64,
    pub(super) alive: AtomicBool,
    /// Calls waiting on their reply, by the id the link gave them.
    pub(super) pending: Mutex<std::collections::HashMap<u64, Sender<Message>>>,
    /// The runner's user and group, when it is another user than the
    /// worker's: the runner split of worker.md section 7.
    pub(super) split: Option<(u32, u32)>,
}

impl Link {
    /// Connect to the runner at `path`. Each `ended` it sends goes to
    /// `ended`; each reply to the call waiting on it.
    pub(super) fn connect(
        path: &Path,
        ended: impl Fn(&Arc<Link>, String, Ended) + Send + 'static,
    ) -> std::io::Result<Arc<Link>> {
        let stream = UnixStream::connect(path)?;
        use std::os::fd::AsRawFd;
        // SAFETY: geteuid cannot fail.
        let own = unsafe { libc::geteuid() };
        let split = runner::peer_ids(stream.as_raw_fd()).filter(|(uid, _)| *uid != own);
        let link = Arc::new(Link {
            writer: Mutex::new(stream.try_clone()?),
            next: AtomicU64::new(1),
            alive: AtomicBool::new(true),
            pending: Mutex::new(std::collections::HashMap::new()),
            split,
        });
        let reading = link.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stream);
            while let Ok(Some(message)) = read(&mut reader) {
                match message {
                    Message::Ended { key, ended: how } => ended(&reading, key, how),
                    reply => {
                        let waiting = reply.id().and_then(|id| reading.lock_pending().remove(&id));
                        if let Some(sent) = waiting {
                            let _ = sent.send(reply);
                        }
                    }
                }
            }
            reading.close();
        });
        Ok(link)
    }

    /// Whether the connection to the runner is still open.
    pub(super) fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub(super) fn lock_pending(
        &self,
    ) -> MutexGuard<'_, std::collections::HashMap<u64, Sender<Message>>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Send `call` under a fresh id and wait for the runner's reply, which
    /// comes back with the id `call` had. An `error` reply is a reply.
    pub(super) fn call(&self, call: Message) -> Result<Message, PortError> {
        let theirs = call.id().unwrap_or_default();
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (sent, received) = mpsc::channel();
        self.lock_pending().insert(id, sent);
        let gone = || failed("the runner's connection closed".to_string());
        if !self.alive.load(Ordering::SeqCst) {
            self.lock_pending().remove(&id);
            return Err(gone());
        }
        let line = call.with_id(id).line();
        let written = self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write_all(line.as_bytes());
        if written.is_err() {
            self.lock_pending().remove(&id);
            return Err(gone());
        }
        received
            .recv()
            .map(|reply| reply.with_id(theirs))
            .map_err(|_| gone())
    }

    /// The call's value, or the error the runner answered with.
    pub(super) fn value(&self, call: Message) -> Result<serde_json::Value, PortError> {
        match self.call(call)? {
            Message::Reply { ok, .. } => Ok(ok),
            Message::Error { error, .. } => Err(error.into_port("job_runner")),
            other => Err(failed(format!(
                "unexpected reply from the runner: {other:?}"
            ))),
        }
    }

    /// Close the connection: the runner refuses every call it carried that
    /// has not yet started, and each caller waiting here fails.
    pub(super) fn close(&self) {
        self.alive.store(false, Ordering::SeqCst);
        self.lock_pending().clear();
        let writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = writer.shutdown(std::net::Shutdown::Both);
    }
}

/// Gives up the token gate when the answer to a `register` is in, whatever
/// it was.
pub(super) struct Ending<'a>(pub(super) &'a rotate::TokenGate);

impl Drop for Ending<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// How long the review worker keeps asking for a fetch token its job's
/// receipt grants: `yardd` writes the receipt as it reads the worker's
/// `started`, which may come a moment after the request.
pub(super) const FETCH_TOKEN_TRIES: [Duration; 6] = [
    Duration::ZERO,
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(400),
    Duration::from_millis(800),
    Duration::from_millis(1600),
];

/// A 1-hour `contents` read token for `repo`, for the job under `job`,
/// asked of `yardd` with the review worker's own `token`: by the network API
/// at `config.url` when it is set, else on the socket `config.socket` names,
/// which a review worker with no network API uses (identities.md section 1).
/// `yardd` gives it only from the job's receipt.
pub(super) fn fetch_token_from(
    config: &WorkerConfig,
    token: &str,
    repo: &str,
    job: &str,
) -> Result<String, PortError> {
    if config.url.is_none() && config.socket.is_none() {
        return Err(failed(
            "the review worker has neither `socket` nor `url` to ask for its fetch token"
                .to_string(),
        ));
    }
    let mut last = None;
    for pause in FETCH_TOKEN_TRIES {
        std::thread::sleep(pause);
        let command = crate::cli::Command::GhToken(crate::cli::GhTokenArgs {
            repo: repo.to_string(),
            workflows: false,
            read_only: false,
            job: Some(job.to_string()),
        });
        match ask_yardd(config, token, command) {
            Ok(issued) => return Ok(issued),
            Err(error) => last = Some(error),
        }
    }
    let error = last.unwrap_or_default();
    Err(failed(format!(
        "the fetch token for {repo}, job {job}: {error}"
    )))
}

/// The trimmed text of `command`'s answer, asked of `yardd` with `token`: by
/// the network API at `config.url` when it is set, else on the socket
/// `config.socket` names.
pub(super) fn ask_yardd(
    config: &WorkerConfig,
    token: &str,
    command: crate::cli::Command,
) -> Result<String, String> {
    let request = crate::service::server::Request {
        command,
        stdin: String::new(),
        token: Some(token.to_string()),
    };
    let answered = match (&config.url, &config.socket) {
        (Some(url), _) => crate::service::server::ask_url(url, &request),
        (None, Some(socket)) => crate::service::server::ask(socket, &request),
        (None, None) => {
            return Err("the worker has neither `socket` nor `url` to ask yardd".to_string());
        }
    }
    .map_err(|error| error.to_string())?;
    Ok(answered.text.trim().to_string())
}

/// Stop the job `key` that `registered.stop` names. A check's base run
/// (`<check key>-base`) and rerun (`<check key>-rerun`) are stopped with
/// their check, which owns them. A key
/// that names no job kind was never launched by a worker: logged, and
/// nothing to stop.
pub(super) fn stop_named(link: &Link, key: &str) -> Result<(), PortError> {
    let owner = key
        .strip_suffix("-base")
        .or_else(|| key.strip_suffix("-rerun"))
        .unwrap_or(key);
    match key_kind(owner) {
        Some(kind) => {
            let key = owner.to_string();
            link.value(Message::Cancel { id: 0, key, kind }).map(drop)
        }
        None => {
            eprintln!("yard worker: {key} names no job kind: not stopping it");
            Ok(())
        }
    }
}
