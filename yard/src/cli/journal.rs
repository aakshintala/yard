//! `yard journal`: the lines a role's sessions write as they go
//! (`docs/design/roles.md`, section 10).
//!
//! Holds: The commands over journal lines.
//!
//! Edit it for: `yard journal add`, `list`, `show` (`docs/design/roles.md`,
//! section 10).

use clap::Subcommand;
use serde::{Deserialize, Serialize};

use super::{CliError, Output, escape, parse_since, parse_ticket};
use crate::store::{JournalFilter, JournalLine, Store, age_words};
use crate::types::{TicketId, Timestamp};

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalCommand {
    /// Write a line, stamped with your role, activation, session, ticket or
    /// topic and the time. Runs only from an activation, or with the chief's
    /// role token, stamped then with role and time. Prints `J-<n>`.
    Add {
        /// The line: the why, or what you hold open. At most 400 bytes.
        #[arg(long)]
        text: String,
        /// An open line of your role that this one closes, `J-<n>`.
        #[arg(long, value_parser = parse_line)]
        closes: Option<i64>,
    },
    /// Print open lines, newest first. A role reads only its own.
    List {
        #[arg(long)]
        role: Option<String>,
        #[arg(long, value_parser = parse_ticket)]
        ticket: Option<TicketId>,
        /// A session: `ticket:<id>`, `topic:<id>`, `post:<id>` or
        /// `activation:<id>`.
        #[arg(long)]
        session: Option<String>,
        /// Only lines written within `<n>h` or `<n>d`.
        #[arg(long, value_parser = parse_since)]
        since: Option<i64>,
        /// Closed lines too, each with the line that closed it.
        #[arg(long)]
        all: bool,
    },
    /// Print one line, open or closed.
    Show {
        /// `J-<n>` or `<n>`.
        #[arg(value_parser = parse_line)]
        id: i64,
    },
}

/// A journal line id, written `J-<n>` or `<n>`.
fn parse_line(text: &str) -> Result<i64, String> {
    text.strip_prefix("J-")
        .unwrap_or(text)
        .parse()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| format!("`{text}` is not a journal line (expected J-<n>)"))
}

/// One line as `list` and `show` print it: id, role, activation and session
/// when it has them, age, text, and the line that closed it.
fn line_text(line: &JournalLine, now: Timestamp) -> String {
    let closed = match line.closed_by {
        Some(by) => format!(" (closed by J-{by})"),
        None => String::new(),
    };
    format!(
        "{} {}{} {} ago: {}{closed}",
        line.name(),
        line.role,
        line.source(),
        age_words(now.0 - line.at.0),
        escape(&line.text)
    )
}

pub(super) fn journal_command(command: &JournalCommand, store: &Store) -> Result<Output, CliError> {
    let now = store.now();
    match command {
        JournalCommand::Add { text, closes } => {
            let line = store.add_journal(text, *closes)?;
            let said = match closes {
                Some(closed) => format!("{} (closes J-{closed})", line.name()),
                None => line.name(),
            };
            Output::new(line, said)
        }
        JournalCommand::List {
            role,
            ticket,
            session,
            since,
            all,
        } => {
            let filter = JournalFilter {
                role: role.clone(),
                ticket: *ticket,
                session: session.clone(),
                since: since.map(|span| Timestamp(now.0.saturating_sub(span))),
                all: *all,
            };
            let lines = store.journal_lines(&filter)?;
            let text = lines
                .iter()
                .map(|line| line_text(line, now))
                .collect::<Vec<_>>()
                .join("\n");
            Output::new(lines, text)
        }
        JournalCommand::Show { id } => {
            let line = store.journal_line(*id)?;
            let text = line_text(&line, now);
            Output::new(line, text)
        }
    }
}
