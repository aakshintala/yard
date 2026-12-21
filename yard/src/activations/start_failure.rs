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
/// without inventing token usage for a job that never ran.
pub(super) fn ended(config: &Config, id: i64) -> Ended {
    let path = path(config, id);
    Ended {
        log: path.is_file().then(|| path.to_string_lossy().into_owned()),
        ..Ended::default()
    }
}
