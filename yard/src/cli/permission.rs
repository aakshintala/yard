//! `yard activation permission`: a tool call a role's session asked for, put to the
//! owner (`docs/design/harness.md`, Amendment 2026-12-05, H12). Only
//! `yard supervise` runs it, with the activation's token; the owner answers
//! on the console, and no command here answers.

use std::io::Read;
use std::time::{Duration, Instant};

use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{ActivationCommand, CliError, Command, Output};
use crate::config::Config;
use crate::store::{Asked, PermissionAsk, Store, StoreError};

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionCommand {
    /// Put the tool call on stdin to the owner and wait for the answer.
    /// Stdin is a JSON object: `tool`, `input` (as the owner is shown it),
    /// `removed`, `reason`, `session` and `input_hash`. Prints the request
    /// once it is answered or expired, or `{"state": "over_limit"}`. Runs
    /// only from an activation.
    Ask,
    /// The request `id` this activation asked, expired first when its wait
    /// is over: what `ask` polls.
    #[command(hide = true)]
    State { id: i64 },
}

/// What `yard supervise` sends on stdin.
#[derive(Debug, Clone, Deserialize)]
struct Asking {
    tool: String,
    input: String,
    #[serde(default)]
    removed: i64,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    session: Option<String>,
    #[serde(default)]
    input_hash: String,
}

/// How often `ask` reads the request's state while it waits.
const POLL: Duration = Duration::from_secs(1);

/// Past the request's own wait, how long `ask` goes on trying to reach
/// `yardd` before it reads the request as expired itself. Well under the
/// MCP client's margin over the wait (60 seconds, `permission::MARGIN`), so
/// the local answer reaches the session before the client's timeout.
const GRACE: Duration = Duration::from_secs(10);

/// In `yardd`: store the request, or read its state.
pub(super) fn permission_command(
    command: &PermissionCommand,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    let Some(activation) = store.caller_activation() else {
        return Err(CliError::Usage(
            "yard activation permission runs only from an activation: it needs the activation's own token"
                .to_string(),
        ));
    };
    match command {
        PermissionCommand::Ask => {
            let mut text = String::new();
            stdin.read_to_string(&mut text).map_err(CliError::Body)?;
            let asking: Asking = serde_json::from_str(&text)
                .map_err(|error| CliError::Usage(format!("the request on stdin: {error}")))?;
            let ask = PermissionAsk {
                activation,
                tool: asking.tool,
                input: asking.input,
                removed: asking.removed,
                reason: asking.reason,
                session: asking.session,
                input_hash: asking.input_hash,
            };
            let wait_ms =
                i64::try_from(config.owner.permission_wait_secs * 1000).unwrap_or(i64::MAX);
            match store.ask_permission(&ask, wait_ms, i64::from(config.owner.permission_open))? {
                Asked::Waiting(request) => {
                    let text = format!("permission request {} waits for the owner", request.id);
                    Output::new(request, text)
                }
                Asked::OverLimit => Output::new(
                    json!({"state": "over_limit"}),
                    "too many requests are waiting for the owner".to_string(),
                ),
            }
        }
        PermissionCommand::State { id } => {
            let request = store.permission_request(*id)?;
            if request.activation != activation {
                return Err(StoreError::NoPermission(*id).into());
            }
            let request = match request.state == "waiting" && request.expires_at <= store.now() {
                true => store
                    .expire_permission(*id, crate::store::ExpiredWhy::Timeout)?
                    .map_or_else(|| store.permission_request(*id), Ok)?,
                false => request,
            };
            let text = request.state.clone();
            Output::new(request, text)
        }
    }
}

/// On the client: ask, then read the state each [`POLL`] until it is not
/// `waiting`. A `yardd` out of reach is tried again until the owner's wait,
/// counted from the ask's reply, and [`GRACE`] have passed; then the
/// request reads as expired. `yardd` expires the stored request on its own
/// tick, so the owner is not left a card for a call that is already denied.
pub(super) fn ask(
    stdin: String,
    ask: &mut dyn FnMut(Command, String) -> Result<Output, CliError>,
) -> Result<Output, CliError> {
    ask_with(stdin, ask, &Instant::now, &std::thread::sleep)
}

fn ask_with(
    stdin: String,
    ask: &mut dyn FnMut(Command, String) -> Result<Output, CliError>,
    now: &dyn Fn() -> Instant,
    sleep: &dyn Fn(Duration),
) -> Result<Output, CliError> {
    let permission = |command| Command::Activation {
        command: ActivationCommand::Permission { command },
    };
    let asked = ask(permission(PermissionCommand::Ask), stdin)?;
    let Some(id) = asked.value["id"].as_i64() else {
        return Ok(asked);
    };
    let wait_ms = asked.value["expires_at"].as_i64().unwrap_or(0)
        - asked.value["asked_at"].as_i64().unwrap_or(0);
    // `yard supervise` counts its cutoff from this line (`permission::STORED`).
    eprintln!(
        "{} {}",
        crate::ports::job_runner::permission::STORED,
        wait_ms.max(0)
    );
    // From the reply, not from before the ask: `yardd` stored the request
    // and began its wait before the reply came back, so a slow ask must not
    // end the wait here before the stored deadline, while the owner can
    // still allow the request.
    let give_up = now() + Duration::from_millis(wait_ms.max(0) as u64) + GRACE;
    loop {
        sleep(POLL);
        match ask(permission(PermissionCommand::State { id }), String::new()) {
            Ok(output) if output.value["state"] != "waiting" => return Ok(output),
            Ok(_) if now() >= give_up => return unreached(id, "still waiting".to_string()),
            Ok(_) => {}
            Err(error) if now() >= give_up => return unreached(id, error.to_string()),
            Err(_) => {}
        }
    }
}

fn unreached(id: i64, why: String) -> Result<Output, CliError> {
    let value: Value = json!({"id": id, "state": "expired", "why": "unreachable"});
    Output::new(value, format!("yardd could not be reached: {why}"))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn reply(value: Value) -> Result<Output, CliError> {
        Output::new(value, String::new())
    }

    /// A `yardd` that takes the ask and then cannot be reached, as time
    /// passes on a clock the sleeps move: the client answers expired once
    /// the owner's wait and the grace are over, which is before the MCP
    /// client's timeout of the wait and `permission::MARGIN`.
    #[test]
    fn a_yardd_gone_after_the_ask_gives_a_local_expiry_before_the_clients_timeout() {
        let base = Instant::now();
        let elapsed = Cell::new(Duration::ZERO);
        let now = || base + elapsed.get();
        let sleep = |by: Duration| elapsed.set(elapsed.get() + by);
        let mut calls = 0;
        let mut yardd = |command: Command, _: String| {
            calls += 1;
            match command {
                Command::Activation {
                    command:
                        ActivationCommand::Permission {
                            command: PermissionCommand::Ask,
                        },
                } => {
                    // The Ask itself takes a few seconds to come back.
                    elapsed.set(elapsed.get() + Duration::from_secs(3));
                    reply(json!({"id": 7, "asked_at": 1_000, "expires_at": 601_000}))
                }
                _ => Err(CliError::Usage("yardd is down".to_string())),
            }
        };
        let output = ask_with("{}".to_string(), &mut yardd, &now, &sleep).unwrap();
        assert_eq!(output.value["state"], "expired");
        assert_eq!(output.value["why"], "unreachable");
        let waited = elapsed.get();
        assert!(waited >= Duration::from_secs(600), "{waited:?}");
        assert!(
            waited < Duration::from_secs(600) + crate::ports::job_runner::permission::MARGIN,
            "{waited:?}"
        );
        // One poll a second, and no more once it gave up.
        assert!(calls > 600 && calls < 640, "{calls}");
    }

    /// An ask that takes longer than the grace to come back does not end the
    /// wait early: the stored deadline began when `yardd` took the ask, so
    /// the client holds on until the wait, counted from the reply, is over.
    #[test]
    fn a_slow_ask_does_not_give_up_before_the_stored_deadline() {
        let base = Instant::now();
        let elapsed = Cell::new(Duration::ZERO);
        let now = || base + elapsed.get();
        let sleep = |by: Duration| elapsed.set(elapsed.get() + by);
        let mut yardd = |command: Command, _: String| match command {
            Command::Activation {
                command:
                    ActivationCommand::Permission {
                        command: PermissionCommand::Ask,
                    },
            } => {
                elapsed.set(elapsed.get() + Duration::from_secs(30));
                reply(json!({"id": 7, "asked_at": 1_000, "expires_at": 601_000}))
            }
            _ => Err(CliError::Usage("yardd is down".to_string())),
        };
        let output = ask_with("{}".to_string(), &mut yardd, &now, &sleep).unwrap();
        assert_eq!(output.value["why"], "unreachable");
        let waited = elapsed.get();
        assert!(waited >= Duration::from_secs(630), "{waited:?}");
    }

    /// A reachable `yardd` that has expired the request says so, and the
    /// client returns it as it is.
    #[test]
    fn an_answer_or_expiry_from_yardd_is_returned_as_it_is() {
        let base = Instant::now();
        let elapsed = Cell::new(Duration::ZERO);
        let now = || base + elapsed.get();
        let sleep = |by: Duration| elapsed.set(elapsed.get() + by);
        let mut polls = 0;
        let mut yardd = |command: Command, _: String| match command {
            Command::Activation {
                command:
                    ActivationCommand::Permission {
                        command: PermissionCommand::Ask,
                    },
            } => reply(json!({"id": 7, "asked_at": 1_000, "expires_at": 601_000})),
            _ => {
                polls += 1;
                match polls {
                    1..=2 => reply(json!({"id": 7, "state": "waiting"})),
                    _ => reply(json!({"id": 7, "state": "expired", "why": "timeout"})),
                }
            }
        };
        let output = ask_with("{}".to_string(), &mut yardd, &now, &sleep).unwrap();
        assert_eq!(output.value["why"], "timeout");
        assert_eq!(elapsed.get(), Duration::from_secs(3));
    }
}
