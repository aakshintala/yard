//! The trusted worker's relay bridge. Sockets come only from the protected
//! administrator mapping installed by provision-role, never a CLI argument.

use super::*;
use crate::worker::protocol::{RelayCommand, RelayRoute};
use std::collections::HashMap;
use std::io::BufReader;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{self, Sender};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(crate) struct Pending {
    next: AtomicU64,
    calls: Mutex<HashMap<u64, Sender<String>>>,
    /// Routes seen by this worker process survive host-link reconnects. The
    /// account runner owns the durable fence across worker restarts.
    routes: Mutex<HashMap<String, RelayRoute>>,
    /// The relays open now, by job key.
    open: Mutex<HashMap<String, Open>>,
}

/// An open relay: the host link it serves and the runner's answer.
struct Open {
    number: u64,
    route: RelayRoute,
    answer: serde_json::Value,
}

impl Pending {
    pub(crate) fn check_role_route(&self, route: &RelayRoute) -> Result<(), String> {
        let routes = self.routes.lock().unwrap_or_else(PoisonError::into_inner);
        if routes.get(&route.key).is_some_and(|saved| saved != route) {
            return Err("worker job key belongs to another saved role route".into());
        }
        Ok(())
    }

    pub(crate) fn bind_role_route(&self, route: &RelayRoute) -> Result<(), String> {
        let mut routes = self.routes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(saved) = routes.get(&route.key) {
            if saved != route {
                return Err("worker job key belongs to another saved role route".into());
            }
        } else {
            routes.insert(route.key.clone(), route.clone());
        }
        Ok(())
    }

    pub(crate) fn reply(&self, id: u64, response: String) {
        if let Some(send) = self
            .calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id)
        {
            let _ = send.send(response);
        }
    }
}

#[derive(serde::Deserialize)]
struct Mapping {
    role: String,
    account: String,
    uid: u32,
    socket: PathBuf,
    service_uid: u32,
}

pub(super) fn mapped(route: &RelayRoute) -> Result<PathBuf, String> {
    if route.role.is_empty()
        || !route
            .role
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err("invalid role mapping name".into());
    }
    let root = if cfg!(target_os = "macos") {
        "/Library/Yard/config"
    } else {
        "/etc/yard"
    };
    let path = PathBuf::from(root).join(format!("target-role-{}.json", route.role));
    for ancestor in path.ancestors() {
        let meta = fs::symlink_metadata(ancestor).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
            return Err("role relay mapping must be protected by the administrator".into());
        }
    }
    read_mapping(route, &path)
}

fn read_mapping(route: &RelayRoute, path: &std::path::Path) -> Result<PathBuf, String> {
    let mapping: Mapping = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    // SAFETY: geteuid cannot fail.
    let own = unsafe { libc::geteuid() };
    if mapping.role != route.role
        || mapping.account != route.account
        || mapping.uid != route.uid
        || mapping.service_uid != own
        || mapping.socket.to_string_lossy() != route.runner
    {
        return Err("relay route differs from the administrator's role mapping".into());
    }
    Ok(mapping.socket)
}

impl Worker {
    pub(super) fn open_role_relay(&self, number: u64, id: u64, route: RelayRoute) {
        self.relay_from_mapping(number, id, route, mapped);
    }

    fn relay_from_mapping(
        &self,
        number: u64,
        id: u64,
        route: RelayRoute,
        mapping: impl FnOnce(&RelayRoute) -> Result<PathBuf, String>,
    ) {
        let result = (|| {
            if self.config.review || self.config.role.is_some() || route.host != self.config.host {
                return Err("relay requires this host's trusted worker".to_string());
            }
            // yardd asks again on every pass over a running job.
            let known = {
                let open = self
                    .relay
                    .open
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                open.get(&route.key)
                    .filter(|open| open.number == number && open.route == route)
                    .map(|open| open.answer.clone())
            };
            if let Some(ok) = known {
                self.answer(number, Message::Reply { id, ok });
                return Ok(());
            }
            let path = mapping(&route)?;
            let mut stream = UnixStream::connect(path).map_err(|e| e.to_string())?;
            if runner::peer_ids(stream.as_raw_fd()).map(|p| p.0) != Some(route.uid) {
                return Err("role runner peer uid differs from the mapping".into());
            }
            stream
                .set_write_timeout(Some(std::time::Duration::from_secs(5)))
                .map_err(|e| e.to_string())?;
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .map_err(|e| e.to_string())?;
            stream
                .write_all(
                    Message::OpenRoleRelay {
                        id,
                        route: Box::new(route.clone()),
                    }
                    .line()
                    .as_bytes(),
                )
                .map_err(|e| e.to_string())?;
            let mut reading = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
            let answer = loop {
                match read(&mut reading).map_err(|e| e.to_string())? {
                    // Watch notifications can arrive before the setup reply.
                    Some(Message::Ended { .. }) => continue,
                    Some(
                        answer @ (Message::Reply { id: got, .. } | Message::Error { id: got, .. }),
                    ) if got == id => break answer,
                    Some(_) => return Err("unexpected role relay setup response".into()),
                    None => return Err("role runner closed before installing relay".into()),
                }
            };
            let Message::Reply { ok, .. } = &answer else {
                self.answer(number, answer);
                return Ok(());
            };
            stream.set_read_timeout(None).map_err(|e| e.to_string())?;
            self.relay
                .open
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    route.key.clone(),
                    Open {
                        number,
                        route: route.clone(),
                        answer: ok.clone(),
                    },
                );
            self.answer(number, answer);
            let writer = Mutex::new(stream);
            let done = std::sync::atomic::AtomicBool::new(false);
            std::thread::scope(|scope| {
                // A lost yardd connection closes the runner link too. No
                // requests survive a reconnect or enter an unsent queue.
                scope.spawn(|| {
                    while !done.load(std::sync::atomic::Ordering::SeqCst)
                        && !self.restarting()
                        && self.live.load(std::sync::atomic::Ordering::SeqCst) == number
                    {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    let _ = writer
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .shutdown(std::net::Shutdown::Both);
                });
                while let Ok(Some(message)) = read(&mut reading) {
                    let (local_id, command) = match message {
                        Message::RoleCommand { id, command } => (id, command),
                        // Runner notifications belong to the lifecycle link,
                        // not this CLI relay connection.
                        Message::Ended { .. } => continue,
                        _ => break,
                    };
                    if command.route != route
                        || command.peer_uid != route.uid
                        || command.request.len() as u64 > crate::service::server::MAX_REQUEST
                    {
                        break;
                    }
                    let writer = &writer;
                    let done = &done;
                    scope.spawn(move || {
                        if let Some(response) = self.forward_role_command(number, *command, done) {
                            let _ = writer
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .write_all(
                                    Message::RoleCommandReply {
                                        id: local_id,
                                        response,
                                    }
                                    .line()
                                    .as_bytes(),
                                );
                        }
                    });
                }
                done.store(true, std::sync::atomic::Ordering::SeqCst);
                let mut open = self
                    .relay
                    .open
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if open
                    .get(&route.key)
                    .is_some_and(|open| open.number == number && open.route == route)
                {
                    open.remove(&route.key);
                }
            });
            Ok::<_, String>(())
        })();
        if let Err(reason) = result {
            self.answer(
                number,
                Message::Error {
                    id,
                    error: CallError::from_port(&failed(reason)),
                },
            );
        }
    }

    fn forward_role_command(
        &self,
        number: u64,
        command: RelayCommand,
        done: &std::sync::atomic::AtomicBool,
    ) -> Option<String> {
        let id = self
            .relay
            .next
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let (send, receive) = mpsc::channel();
        {
            let mut calls = self
                .relay
                .calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if calls.len() >= crate::service::server::MAX_CONNECTIONS {
                // This request was consumed from the runner, so complete it
                // explicitly rather than leaving the CLI waiting forever.
                return Some("{\"error\":\"role relay is busy; try again\"}\n".into());
            }
            calls.insert(id, send);
        }
        self.answer(
            number,
            Message::RoleCommand {
                id,
                command: Box::new(command),
            },
        );
        let result = loop {
            if done.load(std::sync::atomic::Ordering::SeqCst)
                || self.restarting()
                || self.live.load(std::sync::atomic::Ordering::SeqCst) != number
            {
                break None;
            }
            match receive.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(response) => break Some(response),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break None,
            }
        };
        self.relay
            .calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
        result
    }
}
