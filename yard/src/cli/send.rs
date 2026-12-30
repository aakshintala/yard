//! Sending CLI requests to the service over its API or socket.
//!
//! Edit it for: Changes to request routing or sending.

use super::*;
use crate::ports::job_runner::live::SOCKET_URL;
use crate::ports::job_runner::{reach, slot_waits};
use crate::service::server::Response;

#[cfg(test)]
mod tests;

/// Send `request` to `yardd`: to the network API at [`api_url`], else on the
/// config's socket.
pub(super) fn send(config: Option<&Config>, request: &Request) -> Result<Output, CliError> {
    send_within(config, request, None)
}

/// [`send`], giving up on an answer that takes longer than `within`.
pub(super) fn send_within(
    config: Option<&Config>,
    request: &Request,
    within: Option<Duration>,
) -> Result<Output, CliError> {
    // A test names its own address, by `config` or `send_to`: the `YARD_URL`
    // it inherited is a lane's, which names the live `yardd` (t-905).
    let inherited = if cfg!(test) {
        None
    } else {
        std::env::var("YARD_URL").ok()
    };
    send_to_within(config, request, inherited, within)
}

/// [`send`], with `env` standing for `YARD_URL`.
pub(super) fn send_to(
    config: Option<&Config>,
    request: &Request,
    env: Option<String>,
) -> Result<Output, CliError> {
    send_to_within(config, request, env, None)
}

/// [`send_within`], with `env` standing for `YARD_URL`.
pub(super) fn send_to_within(
    config: Option<&Config>,
    request: &Request,
    env: Option<String>,
    within: Option<Duration>,
) -> Result<Output, CliError> {
    let reply = ask(config, request, env, within);
    // A test's commands are not the lane job's that runs the tests.
    if !cfg!(test)
        && let Some(waits) = std::env::var_os(slot_waits::ENV)
    {
        note_reach(std::path::Path::new(&waits), &reply);
    }
    reply.and_then(Response::outcome)
}

/// Mark the job whose slot waits are under `waits` by whether `yardd`
/// answered: a refusal is an answer, and no answer in the time allowed is
/// none. An error that says neither, such as a missing token, leaves the mark.
fn note_reach(waits: &std::path::Path, reply: &Result<Response, CliError>) {
    match reply {
        Ok(_) => reach::note(waits, true),
        Err(CliError::Unreachable(_) | CliError::TimedOut(_)) => reach::note(waits, false),
        Err(_) => {}
    }
}

fn ask(
    config: Option<&Config>,
    request: &Request,
    env: Option<String>,
    within: Option<Duration>,
) -> Result<Response, CliError> {
    if let Some(path) = env.as_deref().and_then(|url| url.strip_prefix("unix://")) {
        if !std::path::Path::new(path).is_absolute() {
            return Err(CliError::Usage(
                "a relay socket URL needs an absolute path".into(),
            ));
        }
        return server::reply_within(std::path::Path::new(path), request, within);
    }
    match (api_url(config, env), config) {
        (Some(url), _) => server::reply_url_within(&url, request, within),
        (None, Some(config)) => server::reply_within(&config.service.socket, request, within),
        (None, None) => Err(CliError::Usage(
            "name the config with --config or YARD_CONFIG, or the network API with YARD_URL"
                .to_string(),
        )),
    }
}

/// The network API address a command is sent to, or `None` for the socket:
/// `YARD_URL` (`env`) when set and not empty, else the config's `[client]
/// url`, whether or not a config is named (t-350, D27). The URL needs a
/// token: with none, [`server::ask_url`] fails naming `YARD_TOKEN`.
/// `YARD_URL` as [`SOCKET_URL`] is the socket whatever the config says.
pub(super) fn api_url(config: Option<&Config>, env: Option<String>) -> Option<String> {
    if env.as_deref() == Some(SOCKET_URL) {
        return None;
    }
    env.filter(|url| !url.is_empty())
        .or_else(|| config.and_then(|config| config.client.url.clone()))
}
