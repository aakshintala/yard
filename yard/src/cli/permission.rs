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

/// Past the request's own expiry, how long `ask` goes on trying to reach
/// `yardd` before it reads the request as expired itself.
const GRACE: Duration = Duration::from_secs(60);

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
/// `waiting`. A `yardd` out of reach is tried again until the request's
/// expiry and [`GRACE`] have passed; then the request reads as expired.
pub(super) fn ask(
    stdin: String,
    ask: &mut dyn FnMut(Command, String) -> Result<Output, CliError>,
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
    let give_up = Instant::now() + Duration::from_millis(wait_ms.max(0) as u64) + GRACE;
    loop {
        std::thread::sleep(POLL);
        match ask(permission(PermissionCommand::State { id }), String::new()) {
            Ok(output) if output.value["state"] != "waiting" => return Ok(output),
            Ok(_) => {}
            Err(error) if Instant::now() >= give_up => {
                let value: Value = json!({"id": id, "state": "expired", "why": "unreachable"});
                return Output::new(value, format!("yardd could not be reached: {error}"));
            }
            Err(_) => {}
        }
    }
}
