//! `yard entry`: set, show, list, trace and end a long-lived entry
//! (`docs/design/roles.md`, section 2d). The rows and the write rule are
//! `crate::store::entries`'s; this checks the scope against the config and
//! prints.
//!
//! Edit it for: `yard entry set`, `show`, `list`, `history` and `end`.

use std::io::Read;
use std::path::PathBuf;

use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::board::read_text;
use super::{CliError, Output, named};
use crate::config::Config;
use crate::store::{Entry, EntryRow, EntryRowKind, EntryScope, Store, shown_at};

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryCommand {
    /// Write the entry's next version, and revive it when it is ended.
    /// Prints the version.
    Set {
        /// `all`, a repo as `owner/name`, or a role.
        scope: String,
        /// Lowercase letters, digits and `-`.
        name: String,
        /// Who writes it. Checked against the caller's token. Default: the
        /// caller.
        #[arg(long)]
        by: Option<String>,
        /// The text, at most 16 KB.
        #[arg(long, required_unless_present = "file", conflicts_with = "file")]
        text: Option<String>,
        /// A file holding the text, or `-` for stdin.
        #[arg(long)]
        file: Option<PathBuf>,
        /// Why this version.
        #[arg(long)]
        why: Option<String>,
    },
    /// Print the entry's newest version, or `--version <n>`.
    Show {
        scope: String,
        name: String,
        #[arg(long)]
        version: Option<i64>,
    },
    /// Print the live entries, of one scope or every one, a line each.
    List {
        scope: Option<String>,
        /// Add the ended ones, each marked `ended <date> by <role>`.
        #[arg(long)]
        #[serde(default)]
        all: bool,
    },
    /// Print every version, oldest first, and each end between them.
    History { scope: String, name: String },
    /// Retire the entry. Its history stays; a later `set` revives it.
    End {
        scope: String,
        name: String,
        /// Who ends it. Checked against the caller's token. Default: the
        /// caller.
        #[arg(long)]
        by: Option<String>,
        #[arg(long)]
        why: String,
    },
}

impl EntryCommand {
    /// The `by` the command's record carries, for `set_by` and the check
    /// against the caller's token.
    pub(crate) fn by_mut(&mut self) -> Option<&mut Option<String>> {
        match self {
            Self::Set { by, .. } | Self::End { by, .. } => Some(by),
            Self::Show { .. } | Self::List { .. } | Self::History { .. } => None,
        }
    }

    /// The name the command claims with `--by`.
    pub(crate) fn claimed(&self) -> Option<&str> {
        match self {
            Self::Set { by, .. } | Self::End { by, .. } => by.as_deref(),
            Self::Show { .. } | Self::List { .. } | Self::History { .. } => None,
        }
    }

    /// Whether the command only reads.
    pub(crate) fn reads(&self) -> bool {
        matches!(
            self,
            Self::Show { .. } | Self::List { .. } | Self::History { .. }
        )
    }

    /// The scope a write names, for the authorization's write rule.
    pub(crate) fn written_scope(&self) -> Option<&str> {
        match self {
            Self::Set { scope, .. } | Self::End { scope, .. } => Some(scope),
            Self::Show { .. } | Self::List { .. } | Self::History { .. } => None,
        }
    }
}

/// `text` as a scope the config knows: a repo it lists, or a role it
/// configures or names as a repo's role.
pub(crate) fn known_scope(text: &str, config: &Config) -> Result<EntryScope, CliError> {
    let scope = EntryScope::parse(text).map_err(CliError::Usage)?;
    let known = match &scope {
        EntryScope::All => true,
        EntryScope::Repo(repo) => config.repos.contains_key(repo),
        EntryScope::Role(role) => {
            config.grants(role).is_some()
                || config
                    .repos
                    .values()
                    .any(|repo| repo.role.as_deref() == Some(role))
        }
    };
    match known {
        true => Ok(scope),
        false => Err(CliError::Usage(format!(
            "the config names no repo or role {text}"
        ))),
    }
}

/// The role the config names for `scope`'s repo, when it is a repo.
pub(crate) fn repo_role<'a>(scope: &EntryScope, config: &'a Config) -> Option<&'a str> {
    match scope {
        EntryScope::Repo(repo) => config.repo_role(repo),
        _ => None,
    }
}

pub(super) fn entry_command(
    command: &EntryCommand,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    match command {
        EntryCommand::Set {
            scope,
            name,
            by,
            text,
            file,
            why,
        } => {
            let scope = known_scope(scope, config)?;
            let text = match (text, file) {
                (Some(text), None) => text.clone(),
                (None, Some(path)) => read_text(path, stdin)?,
                _ => {
                    return Err(CliError::Usage(
                        "give --text <text> or --file <path>, not both".to_string(),
                    ));
                }
            };
            let row = store.set_entry(
                &scope,
                name,
                named(by)?,
                &text,
                why.as_deref(),
                repo_role(&scope, config),
            )?;
            let version = row.version.unwrap_or_default();
            let text = format!("entry {} {name} is at version {version}", scope.word());
            Output::new(row, text)
        }
        EntryCommand::End {
            scope,
            name,
            by,
            why,
        } => {
            let scope = known_scope(scope, config)?;
            let row = store.end_entry(&scope, name, named(by)?, why, repo_role(&scope, config))?;
            let text = format!("entry {} {name} is ended; its history stays", scope.word());
            Output::new(row, text)
        }
        EntryCommand::Show { .. } | EntryCommand::List { .. } | EntryCommand::History { .. } => {
            read(command, store)
        }
    }
}

/// `show`, `list` and `history`: reads that need no config, so they run
/// over a backup copy too (`super::backup`, t-1232).
pub(super) fn read(command: &EntryCommand, store: &Store) -> Result<Output, CliError> {
    match command {
        EntryCommand::Show {
            scope,
            name,
            version,
        } => {
            let scope = EntryScope::parse(scope).map_err(CliError::Usage)?;
            let entry = store.entry(&scope, name, *version)?;
            let text = show_text(store, &entry);
            Output::new(entry, text)
        }
        EntryCommand::List { scope, all } => {
            let scope = scope
                .as_deref()
                .map(EntryScope::parse)
                .transpose()
                .map_err(CliError::Usage)?;
            let entries = store.entries(scope.as_ref(), *all)?;
            let text = match entries.is_empty() {
                true => "no entries".to_string(),
                false => entries
                    .iter()
                    .map(|entry| list_line(store, entry))
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            Output::new(json!({ "entries": entries }), text)
        }
        EntryCommand::History { scope, name } => {
            let scope = EntryScope::parse(scope).map_err(CliError::Usage)?;
            let rows = store.entry_history(&scope, name)?;
            let text = rows.iter().map(history_line).collect::<Vec<_>>().join("\n");
            Output::new(json!({ "rows": rows }), text)
        }
        EntryCommand::Set { .. } | EntryCommand::End { .. } => Err(CliError::Usage(
            "entry set and entry end write: they are not reads".to_string(),
        )),
    }
}

/// `ended <date> by <role>`, the date in the owner's time zone.
fn ended_mark(store: &Store, end: &EntryRow) -> String {
    format!("ended {} by {}", store.date_of(end.at), end.by)
}

/// A header line, then the text as written.
fn show_text(store: &Store, entry: &Entry) -> String {
    let mut head = format!(
        "{} {} v{} by {} at {}",
        entry.scope,
        entry.name,
        entry.version,
        entry.by,
        shown_at(entry.at)
    );
    if let Some(end) = &entry.ended {
        head.push_str(&format!(" ({})", ended_mark(store, end)));
    }
    format!("{head}\n\n{}", entry.text)
}

/// `<scope> <name> v<n> by <role> <date>`, and the end when it is ended.
fn list_line(store: &Store, entry: &Entry) -> String {
    let mut line = format!(
        "{} {} v{} by {} {}",
        entry.scope,
        entry.name,
        entry.version,
        entry.by,
        store.date_of(entry.at)
    );
    if let Some(end) = &entry.ended {
        line.push_str(&format!(", {}", ended_mark(store, end)));
    }
    line
}

/// `v<n> <author> <time>[ -- <why>]`, or `ended <author> <time> -- <why>`.
fn history_line(row: &EntryRow) -> String {
    let head = match row.kind {
        EntryRowKind::Set => format!("v{}", row.version.unwrap_or_default()),
        EntryRowKind::End => "ended".to_string(),
    };
    let mut line = format!("{head} {} {}", row.by, shown_at(row.at));
    if let Some(why) = &row.why {
        line.push_str(&format!(" -- {why}"));
    }
    line
}
