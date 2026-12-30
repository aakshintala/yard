//! A job's continuous unanswered-yardd interval across slot-run calls.

use super::*;
use std::io::Write;

pub(super) struct Outage {
    path: Option<PathBuf>,
    started: Option<u64>,
    limit: Duration,
}

impl Outage {
    pub(super) fn new(dir: Option<&Path>, limit: Duration) -> Self {
        // Beside the wait records, not inside them: their reader owns that directory.
        let path = dir
            .and_then(Path::parent)
            .map(|parent| parent.join("slot-yardd-outage"));
        Self {
            path,
            started: None,
            limit,
        }
    }

    pub(super) fn clear(&mut self) -> Result<(), CliError> {
        self.started = None;
        if let Some(path) = &self.path {
            match std::fs::remove_file(path) {
                Ok(()) => (),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                Err(error) => return Err(fault(error)),
            }
        }
        Ok(())
    }

    pub(super) fn remaining(&self) -> Result<Duration, CliError> {
        let started = match (self.started, &self.path) {
            (Some(started), _) => Some(started),
            (None, Some(path)) => match std::fs::read_to_string(path) {
                Ok(text) => Some(parse(&text)?),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(fault(error)),
            },
            _ => None,
        };
        let elapsed = started.map_or(Duration::ZERO, |start| {
            Duration::from_millis(wall_ms().saturating_sub(start))
        });
        Ok(self
            .limit
            .saturating_sub(elapsed)
            .max(Duration::from_millis(1)))
    }

    pub(super) fn observe(&mut self, first_ask_ms: u64) -> Result<bool, CliError> {
        let now = wall_ms();
        let started = if let Some(started) = self.started {
            started
        } else if let Some(path) = &self.path {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
            {
                Ok(mut file) => {
                    write!(file, "{first_ask_ms}").map_err(fault)?;
                    first_ask_ms
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    parse(&std::fs::read_to_string(path).map_err(fault)?)?
                }
                Err(error) => return Err(fault(error)),
            }
        } else {
            first_ask_ms
        };
        self.started = Some(started);
        Ok(
            now.saturating_sub(started)
                >= u64::try_from(self.limit.as_millis()).unwrap_or(u64::MAX),
        )
    }
}

fn parse(text: &str) -> Result<u64, CliError> {
    text.trim()
        .parse()
        .map_err(|error| fault(std::io::Error::new(std::io::ErrorKind::InvalidData, error)))
}

fn fault(error: std::io::Error) -> CliError {
    CliError::WaitUnreachable(format!(
        "yardd is unreachable; host fault: cannot track slot outage: {error}"
    ))
}
