//! Startup errors kept as an activation's log when no job launched.
//!
//! Holds: durable error text between a failed start and recovery by job key.
//! Edit it for: retaining a startup failure without ending a job that may
//! already have launched (contracts.md, rule 11).

use std::path::PathBuf;

use crate::config::Config;
use crate::store::Ended;

fn path(config: &Config, id: i64) -> PathBuf {
    config
        .jobs
        .state
        .join("activation-start-errors")
        .join(format!("A-{id}.log"))
}

/// Keep the error before the next tick can end a start with no job. This
/// file is separate from the runner's files: a lost reply may still leave
/// a live job, whose result must win over this provisional diagnostic.
pub(super) fn record(config: &Config, id: i64, error: &str) -> std::io::Result<()> {
    let path = path(config, id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(
        path,
        format!("Activation A-{id} could not start: {error}\n"),
    )
}

/// No job result exists. Use its startup error, when one was recorded,
/// without inventing usage: a job that never launched used zero tokens.
pub(super) fn ended(config: &Config, id: i64) -> Ended {
    let path = path(config, id);
    Ended {
        startup_error: path.to_str().and_then(last_line),
        log: path.is_file().then(|| path.to_string_lossy().into_owned()),
        tokens: Some(0),
        ..Ended::default()
    }
}

/// The last nonempty diagnostic line, never the model's stdout.
pub(super) fn last_line(path: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()?
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .map(str::to_owned)
}
