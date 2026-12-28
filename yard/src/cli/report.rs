//! `yard report write`: a repo's report owner writes its standing report
//! (`docs/design/console-api.md`, Standing reports). The file's shape is
//! `crate::service::console::reports::standing`'s; this holds the write to
//! the config's owner and keeps the row.
//!
//! Edit it for: `yard report write`.

use std::io::Read;
use std::path::PathBuf;

use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{CliError, Output, read_text};
use crate::config::Config;
use crate::service::console::reports::standing;
use crate::store::Store;

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportCommand {
    /// Write a repo's standing report from a JSON file. Only the repo's
    /// report owner, or admin, may.
    Write {
        /// The repo, `<owner>/<name>`.
        #[arg(long)]
        repo: String,
        /// The report, a JSON file, or `-` for stdin.
        #[arg(long)]
        file: Option<PathBuf>,
        /// Who writes it. Checked against the caller's token.
        #[arg(long)]
        from: String,
    },
}

impl ReportCommand {
    /// The name the row is kept under, for the check against the caller's
    /// token.
    pub(crate) fn claimed(&self) -> &str {
        match self {
            ReportCommand::Write { from, .. } => from,
        }
    }
}

pub(super) fn report_command(
    command: &ReportCommand,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    let ReportCommand::Write { repo, file, from } = command;
    let Some(path) = file else {
        return Err(CliError::Usage("give --file".to_string()));
    };
    let setting = config
        .repos
        .get(repo)
        .ok_or_else(|| CliError::UnknownRepo(repo.clone()))?
        .report
        .as_ref()
        .ok_or_else(|| CliError::Usage(format!("{repo} names no report owner")))?;
    if *from != setting.owner && from != "admin" {
        return Err(CliError::Usage(format!(
            "only {} writes {}'s report",
            setting.owner, setting.title
        )));
    }
    let body = standing::checked(&read_text(path, stdin)?).map_err(CliError::Usage)?;
    store.write_report(repo, from, &body)?;
    Output::new(
        json!({ "repo": repo, "by": from }),
        format!("wrote {}'s report", setting.title),
    )
}
