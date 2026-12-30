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
    let placed = std::env::var("YARD_SLOT_JOB").ok();
    let job = resolve_job(
        job.as_deref().or(placed.as_deref()),
        std::env::var_os("YARD_SLOT_JOB_FILE")
            .as_deref()
            .map(std::path::Path::new),
    )?;
    super::run(
        &job,
        command,
        *max_wait,
        cli.config.as_deref(),
        &mut bounded,
    )
}

fn resolve_job(job: Option<&str>, file: Option<&std::path::Path>) -> Result<String, CliError> {
    match job {
        Some(job) => Ok(job.to_string()),
        None => {
            let path =
                file.ok_or_else(|| CliError::Usage("slot run needs --job or YARD_JOB".into()))?;
            std::fs::read_to_string(path)
                .map_err(|error| CliError::Usage(format!("cannot read slot job file: {error}")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_file_follows_resume_and_explicit_job_wins() {
        let root = crate::testing::TempDir::new("slot-job", "resolve");
        let file = root.join("job");
        std::fs::write(&file, "first").unwrap();
        assert_eq!(resolve_job(None, Some(&file)).unwrap(), "first");
        std::fs::write(&file, "second").unwrap();
        assert_eq!(resolve_job(None, Some(&file)).unwrap(), "second");
        assert_eq!(resolve_job(Some("ended"), Some(&file)).unwrap(), "ended");
        assert!(resolve_job(None, None).is_err());
    }
}
