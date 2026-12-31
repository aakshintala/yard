//! `yard backup now` (contracts.md, the store, "Off-host push").
//!
//! Holds: The answer of `yard backup now`: the copy's name and one line for
//! each destination.
//!
//! Edit it for: What the command prints and when it exits non-zero.

use std::sync::Arc;

use serde_json::json;

use crate::cli::{CliError, Output};
use crate::config::Config;
use crate::dispatcher::{BackupMade, backup_now};
use crate::ports::clock::Clock;
use crate::service::Shared;

/// Back up and push on the connection's own thread, so the dispatcher's is
/// free and a caller that goes away stops nothing.
pub(super) fn now(
    config: &Config,
    clock: Arc<dyn Clock>,
    shared: &Shared,
) -> Result<Output, CliError> {
    let BackupMade { copy, pushes } = backup_now(config, clock, &shared.backups, &shared.work)
        .map_err(|error| CliError::Service(error.to_string()))?;
    let name = copy
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut lines = vec![name.clone()];
    if pushes.is_empty() {
        lines.push("nothing was pushed: no [service] backup_push destination is set".to_string());
    }
    for push in &pushes {
        let kind = if push.hourly { " (hourly)" } else { "" };
        lines.push(match &push.error {
            None => format!("{}{kind}: pushed", push.destination),
            // A tool's error runs over several lines; a destination has one.
            Some(error) => {
                let why: Vec<_> = error.lines().map(str::trim).collect();
                format!(
                    "{}{kind}: failed: {}",
                    push.destination,
                    why.join(" ").trim()
                )
            }
        });
    }
    let rows: Vec<_> = pushes
        .iter()
        .map(|push| {
            json!({"destination": push.destination, "hourly": push.hourly,
                "ok": push.ok, "error": push.error})
        })
        .collect();
    Ok(Output {
        value: json!({"backup": name, "pushes": rows}),
        text: lines.join("\n"),
        code: u8::from(pushes.iter().any(|push| !push.ok)),
        raw: false,
        notes: Vec::new(),
    })
}
