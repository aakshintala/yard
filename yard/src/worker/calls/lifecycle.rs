//! Forward lifecycle calls only to the protected role mapping. Notifications
//! on this connection are not lane completions and never enter lane inventory.
//! Sends validate the route at the account runner, then the trusted worker
//! posts to the supervisor: the role account itself must not send messages.

use super::*;
use crate::worker::protocol::RelayRoute;
use std::io::{BufRead, BufReader, Read};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::Duration;

mod delivery;

#[cfg(test)]
mod tests;

impl Worker {
    pub(super) fn role_call(&self, number: u64, id: u64, route: RelayRoute, call: Message) {
        self.role_call_at(number, id, route, call, relay::mapped);
    }

    fn role_call_at(
        &self,
        number: u64,
        id: u64,
        route: RelayRoute,
        call: Message,
        mapping: impl FnOnce(&RelayRoute) -> Result<PathBuf, String>,
    ) {
        self.role_call_for(number, id, route, call, mapping, Duration::from_secs(60));
    }

    /// The account-runner RPC deadline, not a deadline on a session's turn.
    fn role_call_for(
        &self,
        number: u64,
        id: u64,
        route: RelayRoute,
        call: Message,
        mapping: impl FnOnce(&RelayRoute) -> Result<PathBuf, String>,
        timeout: Duration,
    ) {
        let answer = (|| {
            self.role_link(number)?;
            if self.config.review || self.config.role.is_some() || route.host != self.config.host {
                return Err("role lifecycle requires this host's trusted worker".to_string());
            }
            protocol::lifecycle::role_call(&route, &call)?;
            let path = mapping(&route)?;
            let mut stream = UnixStream::connect(&path).map_err(|e| e.to_string())?;
            if runner::peer_ids(stream.as_raw_fd()).map(|p| p.0) != Some(route.uid) {
                return Err("role runner peer uid differs from the mapping".into());
            }
            // Refuse a known conflict now, but never remember a route until
            // its durable account runner has actually accepted the request.
            self.relay.check_role_route(&route)?;
            stream
                .set_read_timeout(Some(timeout))
                .map_err(|e| e.to_string())?;
            stream
                .set_write_timeout(Some(timeout))
                .map_err(|e| e.to_string())?;
            let send = match &call {
                Message::Send { text, .. } => Some(text.clone()),
                _ => None,
            };
            let forwarded = if send.is_some() {
                // Route authorization is not delivery. In particular the role
                // account runner must never post as its own untrusted uid.
                Message::Find {
                    id,
                    key: route.key.clone(),
                }
            } else {
                call.with_id(id)
            };
            self.role_link(number)?;
            stream
                .write_all(
                    Message::RoleCall {
                        id,
                        route: Box::new(route.clone()),
                        call: Box::new(forwarded),
                    }
                    .line()
                    .as_bytes(),
                )
                .map_err(|e| e.to_string())?;
            let mut reading = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
            let answer = self.on_role_link(Some(number), &stream, || {
                loop {
                    match read(&mut reading).map_err(|e| e.to_string())? {
                        Some(Message::Ended { .. }) => continue,
                        Some(answer) if answer.id() == Some(id) => return Ok(answer),
                        _ => {
                            return Err(
                                "role runner closed or answered another lifecycle call".into()
                            );
                        }
                    }
                }
            })?;
            if !matches!(answer, Message::Reply { .. } | Message::Started { .. }) {
                return Ok(answer);
            }
            self.relay.bind_role_route(&route)?;
            if let Some(text) = send {
                let Message::Reply { ok, .. } = answer else {
                    return Err("unexpected role route validation reply".into());
                };
                let found: Option<String> =
                    serde_json::from_value(ok).map_err(|e| e.to_string())?;
                if found.as_ref().is_some_and(|key| key != &route.key) {
                    return Err("role runner found another job key".into());
                }
                // A disconnected request may not acquire a new durable claim.
                // Once claimed, finish the post regardless of service-link loss.
                self.role_link(number)?;
                let answer = delivery::deliver(&self.config.state, &route, &text, |text| {
                    let Message::Reply { ok, .. } =
                        self.send_role_message(id, &route, &path, text, timeout)?
                    else {
                        return Err("unexpected delivery reply".into());
                    };
                    serde_json::from_value(ok).map_err(|e| e.to_string())
                })?;
                Ok(Message::Reply {
                    id,
                    ok: serde_json::json!(answer),
                })
            } else {
                Ok(answer)
            }
        })()
        .unwrap_or_else(|reason| Message::Error {
            id,
            error: CallError::from_port(&failed(reason)),
        });
        self.answer(number, answer);
    }

    fn role_link(&self, number: u64) -> Result<(), String> {
        if self.restarting() || self.live.load(std::sync::atomic::Ordering::SeqCst) != number {
            return Err("role lifecycle connection was replaced".into());
        }
        Ok(())
    }

    /// Wait without a turn-length timeout. Control calls are tied to their
    /// service link. A claimed send passes `None`: it survives link loss but
    /// still closes on worker restart so it cannot hold the restart drain.
    fn on_role_link(
        &self,
        number: Option<u64>,
        stream: &UnixStream,
        answer: impl FnOnce() -> Result<Message, String>,
    ) -> Result<Message, String> {
        let guard = stream.try_clone().map_err(|e| e.to_string())?;
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::SeqCst)
                    && !self.restarting()
                    && number.is_none_or(|number| self.role_link(number).is_ok())
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                if !done.load(std::sync::atomic::Ordering::SeqCst) {
                    let _ = guard.shutdown(std::net::Shutdown::Both);
                }
            });
            let result = answer();
            done.store(true, std::sync::atomic::Ordering::SeqCst);
            result
        })
    }

    fn send_role_message(
        &self,
        id: u64,
        route: &RelayRoute,
        runner: &std::path::Path,
        text: &str,
        timeout: Duration,
    ) -> Result<Message, String> {
        // Both components came from the protected mapping and checked key;
        // no account-runner response or client-selected path is followed.
        let socket = runner.with_extension("send").join(&route.key);
        let mut stream = match UnixStream::connect(&socket) {
            Ok(stream) => stream,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Ok(Message::Reply {
                    id,
                    ok: serde_json::json!("ended"),
                });
            }
            Err(e) => return Err(e.to_string()),
        };
        if runner::peer_ids(stream.as_raw_fd()).map(|p| p.0) != Some(route.uid) {
            return Err("role supervisor peer uid differs from the mapping".into());
        }
        stream
            .set_write_timeout(Some(timeout))
            .map_err(|e| e.to_string())?;
        stream.set_read_timeout(None).map_err(|e| e.to_string())?;
        let text = serde_json::to_string(text).map_err(|e| e.to_string())?;
        writeln!(stream, "send {text}").map_err(|e| e.to_string())?;
        // Service-link loss does not cancel receipt collection. Worker
        // restart does; an interrupted read leaves the durable claim uncertain.
        self.on_role_link(None, &stream, || {
            let mut line = String::new();
            BufReader::new(&stream)
                .take(16)
                .read_line(&mut line)
                .map_err(|e| e.to_string())?;
            match line.as_str() {
                "sent\n" | "held\n" | "ended\n" => Ok(Message::Reply {
                    id,
                    ok: serde_json::json!(line.trim_end()),
                }),
                _ => Err("role supervisor closed or returned no delivery acknowledgement".into()),
            }
        })
    }
}
