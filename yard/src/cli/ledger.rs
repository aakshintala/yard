//! `yard ledger`: what the roles changed at a stand-up, the figure each
//! change should move, and whether it did (`docs/design/roles.md`, section
//! 4). Only the stand-up's chair sets a measure or records an outcome.
//!
//! Holds: The commands over the ledger.
//!
//! Edit it for: `yard ledger` (`docs/design/roles.md`, section 4).

use clap::Subcommand;
use serde::{Deserialize, Serialize};

use super::{CliError, Output, escape, named};
use crate::store::{FigureOf, LedgerEntry, Outcome, Store, number};

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LedgerCommand {
    /// Name the figure an entry's change should move; yardd stores its
    /// value now, over the `--check-after` days before now. The chair only.
    Measure {
        /// `LE-<n>` or `<n>`.
        #[arg(value_parser = parse_entry)]
        id: i64,
        /// One of the names the stand-up's root lists (docs/contracts.md,
        /// "The ledger").
        #[arg(long)]
        figure: String,
        /// When the entry comes due: `<n>d`. Default: 7d.
        #[arg(long, value_parser = parse_days)]
        check_after: Option<i64>,
        /// The role a role's figure is measured for. Default: the role
        /// that made the change.
        #[arg(long)]
        role: Option<String>,
        /// The repo a repo's figure is measured for, `owner/name`.
        #[arg(long)]
        repo: Option<String>,
        /// For `parks_per_day`: one park reason, such as `questions` or
        /// `spec_gap`. Default: every reason.
        #[arg(long)]
        reason: Option<String>,
        /// Who sets it. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Record what an entry's change did, once it is due. The chair only.
    /// `--too-few` puts it due again after another `check_after`.
    Outcome {
        #[arg(value_parser = parse_entry)]
        id: i64,
        #[arg(long, group = "outcome")]
        helped: bool,
        #[arg(long, group = "outcome")]
        no_change: bool,
        #[arg(long, group = "outcome")]
        worse: bool,
        #[arg(long, group = "outcome")]
        too_few: bool,
        /// What the figure showed.
        #[arg(long)]
        text: String,
        /// Who records it. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Print the entries, oldest first.
    List {
        /// Only those due: past `check_after` with no outcome yet.
        #[arg(long)]
        due: bool,
        /// Only those this role made.
        #[arg(long)]
        role: Option<String>,
    },
}

/// A ledger entry id: `LE-<n>` or `<n>`.
fn parse_entry(text: &str) -> Result<i64, String> {
    text.strip_prefix("LE-")
        .unwrap_or(text)
        .parse()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| format!("`{text}` is not a ledger entry (expected LE-<n>)"))
}

/// A number of days: `<n>d`.
fn parse_days(text: &str) -> Result<i64, String> {
    text.strip_suffix('d')
        .and_then(|days| days.parse::<i64>().ok())
        .filter(|days| *days >= 1)
        .ok_or_else(|| format!("`{text}` is not a number of days (expected <n>d, at least 1d)"))
}

/// One entry: id, stand-up, state, who made it, what changed, the measure
/// with its value then, the due time and the outcome, tab-separated.
fn line(entry: &LedgerEntry) -> String {
    let then = match (&entry.measure, entry.value_then) {
        (Some(_), Some(value)) => format!(" then {}", number(value)),
        (Some(_), None) => " then -".to_string(),
        _ => String::new(),
    };
    let due = entry
        .due_at
        .map_or("-".to_string(), crate::store::format_at);
    let outcome = match (&entry.outcome, &entry.note) {
        (Some(outcome), Some(note)) => format!("{outcome}: {}", escape(note)),
        (Some(outcome), None) => outcome.clone(),
        _ => "-".to_string(),
    };
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}{then}\tdue {due}\t{outcome}",
        entry.name(),
        crate::store::standup_name(entry.standup),
        entry.state,
        entry.by,
        escape(&entry.change),
        entry.figure_words(),
    )
}

pub(super) fn ledger_command(command: &LedgerCommand, store: &Store) -> Result<Output, CliError> {
    let entry = match command {
        LedgerCommand::List { due, role } => {
            let entries = store.ledger(*due, role.as_deref())?;
            let mut lines = Vec::new();
            for entry in &entries {
                lines.push(match *due {
                    true => store.due_line(entry)?,
                    false => line(entry),
                });
            }
            return Output::new(entries, lines.join("\n"));
        }
        LedgerCommand::Measure {
            id,
            figure,
            check_after,
            role,
            repo,
            reason,
            by,
        } => {
            let of = FigureOf {
                role: role.clone(),
                repo: repo.clone(),
                reason: reason.clone(),
            };
            store.ledger_measure(*id, named(by)?, figure, &of, *check_after)?
        }
        LedgerCommand::Outcome {
            id,
            helped,
            no_change,
            worse,
            too_few,
            text,
            by,
        } => {
            let outcome = match (helped, no_change, worse, too_few) {
                (true, ..) => Outcome::Helped,
                (_, true, ..) => Outcome::NoChange,
                (_, _, true, _) => Outcome::Worse,
                (.., true) => Outcome::TooFew,
                _ => {
                    return Err(CliError::Usage(
                        "give one of --helped, --no-change, --worse, --too-few".to_string(),
                    ));
                }
            };
            store.ledger_outcome(*id, named(by)?, outcome, text)?
        }
    };
    let text = line(&entry);
    Output::new(entry, text)
}
