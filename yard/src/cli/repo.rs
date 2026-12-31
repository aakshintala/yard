//! The arguments of `yard repo`. Edit this module when its subcommands or
//! their flags change.

use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Subcommand)]
#[serde(rename_all = "snake_case")]
pub enum RepoCommand {
    /// What GitHub says about a repo, served or not: its default branch,
    /// Apps, workflows, check names and paths. Changes nothing.
    Look(RepoLookArgs),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Args)]
pub struct RepoLookArgs {
    /// `owner/name`.
    pub repo: String,
    /// Print this file of the default branch instead: text, up to 256 KB.
    #[arg(long)]
    pub file: Option<String>,
}
