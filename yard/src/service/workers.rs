//! The worker listener: `yardd` accepts each worker's connection on
//! `[service] worker_listen`, checks its `register` and then routes the
//! worker's lines to its [`Connection`]. See `docs/design/worker.md`.

use std::io::BufReader;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;

use super::{ServiceError, Shared, reserve_unfinished};
use crate::cli::live_ports;
use crate::config::Config;
use crate::ports::clock::SystemClock;
use crate::ports::job_runner::remote::{Connection, RemoteJobRunner, Workers};
use crate::store::Store;
use crate::worker::protocol::{Message, VERSION};
use crate::worker::read;

/// How long a worker's jobs may outlive its last heartbeat ack.
pub const LEASE_SECS: u64 = 7200;

/// The listener and what it needs to accept and serve workers.
pub struct Listener {
    pub config: Config,
    pub yard: PathBuf,
    pub shared: Arc<Shared>,
    pub workers: Arc<Workers>,
}

impl Listener {
    /// Accept workers until the listener fails, one thread each.
    pub fn serve(self, listener: TcpListener) {
        let me = Arc::new(self);
        for stream in listener.incoming() {
            match stream {
                Ok(stream) => {
                    let me = me.clone();
                    std::thread::spawn(move || me.connection(stream));
                }
                Err(error) => eprintln!("yardd: worker accept: {error}"),
            }
        }
    }

    fn connection(&self, stream: TcpStream) {
        let Ok(writer) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(stream);
        let host = match read(&mut reader) {
            Ok(Some(message)) => match self.check(&message) {
                Ok(host) => host,
                Err(reason) => {
                    eprintln!("yardd: refused a worker: {reason}");
                    let connection = Connection::new("", writer);
                    let _ = connection.send(&Message::Refused { reason });
                    connection.close();
                    return;
                }
            },
            _ => return,
        };
        let connection = Arc::new(Connection::new(&host, writer));
        if !self.workers.insert(connection.clone()) {
            let reason = format!("a worker for {host} is already connected");
            let _ = connection.send(&Message::Refused { reason });
            connection.close();
            return;
        }
        let registered = Message::Registered {
            lease_secs: LEASE_SECS,
            stop: Vec::new(),
        };
        if connection.send(&registered).is_err() {
            self.workers.remove(&connection);
            return;
        }
        self.reserve(&host);
        loop {
            match read(&mut reader) {
                Ok(Some(Message::Heartbeat { seq, .. })) => {
                    let _ = connection.send(&Message::HeartbeatAck { seq });
                }
                Ok(Some(message)) => connection.receive(message),
                Ok(None) | Err(_) => break,
            }
        }
        self.workers.remove(&connection);
    }

    /// The host a `register` proves, or why it is refused.
    fn check(&self, message: &Message) -> Result<String, String> {
        let Message::Register {
            host,
            token,
            version,
            clones,
            worktrees,
            ..
        } = message
        else {
            return Err(format!("the first line was not register: {message:?}"));
        };
        let configured = self.config.hosts.get(host);
        let Some(path) = configured.and_then(|host| host.worker_token.as_ref()) else {
            return Err(format!("host {host} has no worker_token in yard.toml"));
        };
        let expected = std::fs::read_to_string(path)
            .map_err(|e| format!("token file {}: {e}", path.display()))?;
        if !same(expected.trim().as_bytes(), token.as_bytes()) {
            return Err(format!("wrong token for host {host}"));
        }
        if version != VERSION {
            return Err(format!("worker version {version} is not yardd's {VERSION}"));
        }
        // Until git runs in the worker, both sides must mean the same disk.
        let (want_clones, want_worktrees) = (&self.config.clones, &self.config.worktrees);
        if clones != want_clones || worktrees != want_worktrees {
            return Err(format!(
                "the worker's clones {} and worktrees {} must equal yard.toml's clones {} \
                 and worktrees {} until git runs in the worker",
                clones.display(),
                worktrees.display(),
                want_clones.display(),
                want_worktrees.display()
            ));
        }
        Ok(host.clone())
    }

    /// On a host's first registration, hold its unfinished jobs' build slots
    /// through the worker, then let passes launch there. Runs on its own
    /// thread: its calls need this connection's reader running.
    fn reserve(&self, host: &str) {
        if !self.shared.lock().awaiting.contains(host) {
            return;
        }
        let (config, yard) = (self.config.clone(), self.yard.clone());
        let (shared, workers, host) = (self.shared.clone(), self.workers.clone(), host.to_string());
        std::thread::spawn(move || {
            let reserved = (|| -> Result<(), ServiceError> {
                let store = Store::open(&config.database, Arc::new(SystemClock))?;
                let policy = live_ports(&config, &yard, None)?.jobs;
                let jobs = RemoteJobRunner {
                    workers,
                    host: host.clone(),
                    policy,
                };
                reserve_unfinished(&store, &host, &shared.slots, &jobs)
            })();
            match reserved {
                Ok(()) => {
                    shared.lock().awaiting.remove(&host);
                }
                Err(error) => eprintln!("yardd: reserving jobs on {host}: {error}"),
            }
        });
    }
}

/// Whether two byte strings are equal, in time that depends only on their
/// lengths.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
