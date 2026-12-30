//! The CLI transport on an already authenticated, live worker connection.
//! It reuses the normal command admission and audit path, not bearer auth.

use super::*;
use crate::ports::job_runner::remote::Connection;
use crate::worker::protocol::RelayCommand;

#[cfg(test)]
mod tests;

impl Server {
    pub(crate) fn answer_relay(
        &self,
        host: &str,
        connection: &Arc<Connection>,
        command: &RelayCommand,
    ) -> (String, Option<JobId>) {
        let unauthorized = || Response::Error("unauthorized".into());
        let mut read_job = None;
        let answer = (|| {
            if command.request.len() as u64 > MAX_REQUEST {
                return unauthorized();
            }
            let Ok(request) = serde_json::from_str::<Request>(&command.request) else {
                return unauthorized();
            };
            let Some(token) = request.token.as_deref() else {
                return unauthorized();
            };
            if let Some(refusal) = self.deploy_refusal(&request.command) {
                return refusal;
            }
            let cleanup = matches!(
                request.command,
                Command::Build(BuildCommand::Slot {
                    command: SlotCommand::Free { .. }
                })
            );
            let caller = connection.gated(|| {
                // A stale connection is not a new connection's host identity.
                if !self
                    .shared
                    .workers
                    .get(host)
                    .is_some_and(|live| Arc::ptr_eq(&live, connection))
                {
                    return Ok(None);
                }
                let config = self.config.get();
                Store::open_configured(&config, self.clock.clone()).and_then(|store| {
                    let resolve = if cleanup {
                        actor::resolve_relay_cleanup
                    } else {
                        actor::resolve_relay
                    };
                    resolve(
                        &store,
                        &config,
                        token,
                        host,
                        &command.route,
                        command.peer_uid,
                    )
                })
            });
            let Some(Ok(Some(caller))) = caller else {
                return unauthorized();
            };
            if cleanup {
                return match &caller.token {
                    Presented::Valid(row) => self
                        .release_token(&request, row)
                        .unwrap_or_else(unauthorized),
                    _ => unauthorized(),
                };
            }
            let mut gone = || !connection.alive();
            let waited = waited_job(&request, &caller);
            let from = format!("relay/{host}");
            let answer = self.respond_as(&request, Ok(caller), Some(&from), &mut gone);
            if matches!(&answer, Response::Ok(_)) {
                read_job = waited;
            }
            answer
        })();
        let mut line = serde_json::to_string(&answer)
            .unwrap_or_else(|_| "{\"error\":\"unauthorized\"}".into());
        line.push('\n');
        (line, read_job)
    }
}
