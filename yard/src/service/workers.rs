//! The worker listener: `yardd` accepts each worker's connection on
//! `[service] worker_listen`, checks its `register` and then routes the
//! worker's lines to its [`Connection`]. See `docs/design/worker.md`.

use std::io::BufReader;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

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

/// How long a worker may stay silent before yardd drops it. The worker
/// heartbeats every 15 s.
pub const SILENCE: Duration = Duration::from_secs(45);

/// How long a failed reservation waits before it tries again.
const RESERVE_RETRY: Duration = Duration::from_secs(2);

/// The listener and what it needs to accept and serve workers.
pub struct Listener {
    pub config: Config,
    pub yard: PathBuf,
    pub shared: Arc<Shared>,
    pub workers: Arc<Workers>,
    /// How long a connection may send nothing before it is dropped.
    pub silence: Duration,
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
        // A link that dies without a FIN would block the reader forever and
        // keep the host's slot taken; a timeout ends the loop below.
        if stream.set_read_timeout(Some(self.silence)).is_err() {
            return;
        }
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
        self.reserve(&host, connection.clone());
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
    /// thread: its calls need this connection's reader running. A failure is
    /// retried while `connection` lives; a new connection starts it again.
    fn reserve(&self, host: &str, connection: Arc<Connection>) {
        if !self.shared.lock().awaiting.contains(host) {
            return;
        }
        let (config, yard) = (self.config.clone(), self.yard.clone());
        let (shared, workers, host) = (self.shared.clone(), self.workers.clone(), host.to_string());
        std::thread::spawn(move || {
            let attempt = || -> Result<(), ServiceError> {
                let store = Store::open(&config.database, Arc::new(SystemClock))?;
                let policy = live_ports(&config, &yard, None)?.jobs;
                let jobs = RemoteJobRunner {
                    workers: workers.clone(),
                    host: host.clone(),
                    policy,
                };
                reserve_unfinished(&store, &host, &shared.slots, &jobs)
            };
            let what = format!("reserving jobs on {host}");
            if retry_while(|| connection.alive(), RESERVE_RETRY, &what, attempt) {
                shared.lock().awaiting.remove(&host);
            }
        });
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
    use std::cell::Cell;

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
}
