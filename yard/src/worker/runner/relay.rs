//! Job-specific CLI sockets in the role account. Only framed yard requests
//! are forwarded; this is neither a shell nor a general byte proxy.

use super::*;
use crate::worker::protocol::{RelayCommand, RelayRoute};
use std::collections::HashMap;
use std::io::BufRead;
use std::os::unix::fs::PermissionsExt;
use std::sync::mpsc::{self, Sender};

#[cfg(test)]
mod tests;

/// How long a job's relay outlives it, for the slot clean-up that still
/// calls `yardd` after the session ended; also how long one waits for a
/// launch that never comes, when the start failed after opening it.
const AFTER_END: Duration = Duration::from_secs(600);

#[derive(Default)]
pub(super) struct Pending {
    next: AtomicU64,
    calls: Mutex<HashMap<u64, Sender<String>>>,
}

/// A job's open CLI socket, by the connection it forwards to.
pub(super) struct Open {
    peer: Arc<Peer>,
}

impl Pending {
    pub(super) fn reply(&self, id: u64, response: String) {
        if let Some(waiting) = self
            .calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id)
        {
            let _ = waiting.send(response);
        }
    }
}

impl Runner {
    /// The CLI socket of the job `key`: a short private name, whatever the
    /// key's length, and the same each time its relay is opened.
    fn relay_path(&self, key: &str) -> PathBuf {
        let name = crate::service::actor::hash(key);
        self.config.state.join(format!("cli-{}.sock", &name[..16]))
    }

    /// The `YARD_URL` of the job `key`, on a machine reached by relay.
    pub(super) fn relay_url(&self, key: &str) -> String {
        format!("unix://{}", self.relay_path(key).display())
    }

    pub(super) fn open_role_relay(
        self: &Arc<Self>,
        peer: &Arc<Peer>,
        route: RelayRoute,
    ) -> Result<Answer, PortError> {
        let target = self
            .config
            .role
            .as_ref()
            .and_then(|r| r.target.as_ref())
            .ok_or_else(|| failed("CLI relay requires a provisioned role runner".into()))?;
        // SAFETY: geteuid cannot fail.
        let own = unsafe { libc::geteuid() };
        if route.role != target.name
            || route.account != target.account
            || route.uid != own
            || route.runner != self.config.runner.to_string_lossy()
            || route.generation <= 0
        {
            return Err(failed(
                "CLI relay route does not match this account runner".into(),
            ));
        }
        check_key(&route.key)?;
        let path = self.relay_path(&route.key);
        // Held while the socket file is replaced, so the end of a relay on a
        // lost connection never removes the one that took its place.
        let mut relays = self.relays.lock().unwrap_or_else(PoisonError::into_inner);
        // What an earlier relay left, or one a killed runner never removed.
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(failed(format!("replacing CLI relay: {e}")));
            }
            _ => {}
        }
        let listener =
            UnixListener::bind(&path).map_err(|e| failed(format!("binding CLI relay: {e}")))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .map_err(|e| failed(format!("protecting CLI relay: {e}")))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| failed(e.to_string()))?;
        let open = Open { peer: peer.clone() };
        relays.insert(route.key.clone(), open);
        drop(relays);
        let url = self.relay_url(&route.key);
        let runner = self.clone();
        let peer = peer.clone();
        std::thread::spawn(move || {
            let job = runner.config.state.join(&route.key);
            while peer.open() && !runner.stopping.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // No uid supplied in a request is used as evidence.
                        if peer_uid(stream.as_raw_fd()) != Some(route.uid) {
                            continue;
                        }
                        let peer = peer.clone();
                        let route = route.clone();
                        std::thread::spawn(move || serve_cli(&peer, stream, route));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if unused_long(&job, &path) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(20))
                    }
                    Err(_) => break,
                }
            }
            let mut relays = runner.relays.lock().unwrap_or_else(PoisonError::into_inner);
            if relays
                .get(&route.key)
                .is_some_and(|open| Arc::ptr_eq(&open.peer, &peer))
            {
                relays.remove(&route.key);
                let _ = fs::remove_file(path);
            }
            drop(relays);
            // The connection was this relay's alone; its worker sees it end.
            let writer = peer.writer.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = writer.shutdown(std::net::Shutdown::Both);
        });
        Ok(Answer::Value(serde_json::json!({"url": url})))
    }
}

/// Whether the job in the folder `job` ended, or was stopped, over
/// [`AFTER_END`] ago; for one never launched, whether its relay's `socket`
/// was opened that long ago. A running job's relay stays.
fn unused_long(job: &Path, socket: &Path) -> bool {
    let old = |path: &Path| {
        fs::metadata(path)
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > AFTER_END))
    };
    let lock = job.join("lock");
    if old(&job.join("exit")) {
        return true;
    }
    match fs::read_to_string(&lock) {
        // Cancelled, perhaps before any launch, which leaves no exit record.
        Ok(text) => text.trim() == STOPPED && old(&lock),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound && old(socket),
    }
}

fn serve_cli(peer: &Peer, mut stream: UnixStream, route: RelayRoute) {
    // On macOS an accepted socket keeps the listener's non-blocking mode, and
    // the read below would fail when the request has not arrived yet.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let Ok(reading) = stream.try_clone() else {
        return;
    };
    let mut request = String::new();
    if BufReader::new(reading)
        .take(crate::service::server::MAX_REQUEST + 1)
        .read_line(&mut request)
        .is_err()
        || !request.ends_with('\n')
        || request.len() as u64 > crate::service::server::MAX_REQUEST
    {
        return;
    }
    let id = peer.relay.next.fetch_add(1, Ordering::SeqCst);
    let (send, receive) = mpsc::channel();
    {
        let mut calls = peer
            .relay
            .calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if calls.len() >= crate::service::server::MAX_CONNECTIONS {
            return;
        }
        calls.insert(id, send);
    }
    peer.send(&Message::RoleCommand {
        id,
        command: Box::new(RelayCommand {
            peer_uid: route.uid,
            route,
            request,
        }),
    });
    while peer.open() && !hung_up(&stream) {
        match receive.recv_timeout(Duration::from_millis(100)) {
            Ok(response) => {
                let _ = stream.write_all(response.as_bytes());
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
    }
    peer.relay
        .calls
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&id);
}

pub(crate) fn hung_up(stream: &UnixStream) -> bool {
    let mut fd = libc::pollfd {
        fd: stream.as_raw_fd(),
        events: HANGUP_EVENT,
        revents: 0,
    };
    // SAFETY: one live fd, zero timeout, no memory retained by poll.
    unsafe {
        libc::poll(&mut fd, 1, 0) > 0
            && fd.revents & (libc::POLLHUP | libc::POLLERR | HANGUP_EVENT) != 0
    }
}
