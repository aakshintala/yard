//! `yard slot run`'s dispatch from the CLI: the cap and a request that gives
//! up on a slow answer (D-646-1), kept out of `cli.rs`.

use std::time::Duration;

use super::super::{BuildCommand, SlotCommand};
use super::super::{Cli, CliError, Command, Config, Output, Request, send_within};

/// Run `yard slot run` for `cli`, sending each request with the token and
/// the time left to it.
pub(in crate::cli) fn run(
    cli: &Cli,
    config: Option<&Config>,
    token: &Option<String>,
) -> Result<Output, CliError> {
    let Command::Build(BuildCommand::Slot {
        command:
            SlotCommand::Run {
                job,
                command,
                max_wait,
            },
    }) = &cli.command
    else {
        return Err(CliError::Usage("not a slot run".to_string()));
    };
    let mut bounded = |command: Command, stdin: String, within: Option<Duration>| {
        let request = Request {
            command,
            stdin,
            token: token.clone(),
        };
        send_within(config, &request, within)
    };
    super::run(job, command, *max_wait, cli.config.as_deref(), &mut bounded)
}
