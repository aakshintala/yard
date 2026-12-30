//! Forward lifecycle calls only to the protected role mapping. Notifications
//! on this connection are not lane completions and never enter lane inventory.

use super::*;
use crate::worker::protocol::RelayRoute;
use std::io::BufReader;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::Duration;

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
        let answer = (|| {
            if self.config.review
                || self.config.role.is_some()
                || route.host != self.config.host
                || self.live.load(std::sync::atomic::Ordering::SeqCst) != number
            {
                return Err("role lifecycle requires this host's trusted worker".to_string());
            }
            protocol::lifecycle::role_call(&route, &call)?;
            let path = mapping(&route)?;
            let mut stream = UnixStream::connect(path).map_err(|e| e.to_string())?;
            if runner::peer_ids(stream.as_raw_fd()).map(|p| p.0) != Some(route.uid) {
                return Err("role runner peer uid differs from the mapping".into());
            }
            self.relay.bind_role_route(&route)?;
            let timeout = Duration::from_secs(60);
            stream
                .set_read_timeout(Some(timeout))
                .map_err(|e| e.to_string())?;
            stream
                .set_write_timeout(Some(timeout))
                .map_err(|e| e.to_string())?;
            if self.live.load(std::sync::atomic::Ordering::SeqCst) != number {
                return Err("role lifecycle connection was replaced".into());
            }
            stream
                .write_all(
                    Message::RoleCall {
                        id,
                        route: Box::new(route),
                        call: Box::new(call.with_id(id)),
                    }
                    .line()
                    .as_bytes(),
                )
                .map_err(|e| e.to_string())?;
            let guard = stream.try_clone().map_err(|e| e.to_string())?;
            let mut reading = BufReader::new(stream);
            let done = std::sync::atomic::AtomicBool::new(false);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    while !done.load(std::sync::atomic::Ordering::SeqCst)
                        && !self.restarting()
                        && self.live.load(std::sync::atomic::Ordering::SeqCst) == number
                    {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    if !done.load(std::sync::atomic::Ordering::SeqCst) {
                        let _ = guard.shutdown(std::net::Shutdown::Both);
                    }
                });
                let answer = (|| loop {
                    match read(&mut reading).map_err(|e| e.to_string())? {
                        Some(Message::Ended { .. }) => continue,
                        Some(answer) if answer.id() == Some(id) => return Ok(answer),
                        _ => {
                            return Err(
                                "role runner closed or answered another lifecycle call".into()
                            );
                        }
                    }
                })();
                done.store(true, std::sync::atomic::Ordering::SeqCst);
                answer
            })
        })()
        .unwrap_or_else(|reason| Message::Error {
            id,
            error: CallError::from_port(&failed(reason)),
        });
        self.answer(number, answer);
    }
}
