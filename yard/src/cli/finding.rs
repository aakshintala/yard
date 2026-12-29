//! `yard finding`: a role's corrections to a ticket's findings (t-757).

use clap::Subcommand;
use serde::{Deserialize, Serialize};

use super::{CliError, Command, Output, named, not_this_command};
use crate::store::{Cause, CauseReason, Store};
use crate::types::FindingId;

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingCommand {
    /// Correct the cause a verify gave open findings of one ticket: one of
    /// implementation, spec_gap, test_gap or environment. Clearing the last
    /// `environment` cause lifts the ticket's `environment` park, and its
    /// fix runs (review-rounds.md, section 1d).
    Cause {
        /// The findings, by id, then the cause they take.
        #[arg(required = true, num_args = 2..)]
        ids_then_cause: Vec<String>,
        /// The decision on the ticket that holds the reason, `D-<ticket>-<n>`.
        #[arg(long, conflicts_with = "text")]
        decision: Option<String>,
        /// The reason, recorded as a new `role` decision on the ticket.
        #[arg(long)]
        text: Option<String>,
        /// The role correcting it. Checked against the caller's token: it
        /// must be the caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

/// The ids and the cause `ids_then_cause` holds: every word but the last is
/// a finding id, the last a cause.
pub(crate) fn ids_and_cause(words: &[String]) -> Result<(Vec<FindingId>, Cause), CliError> {
    let Some((cause, ids)) = words.split_last() else {
        return Err(CliError::Usage(
            "name the findings, then the cause".to_string(),
        ));
    };
    let cause: Cause =
        serde_json::from_value(serde_json::Value::String(cause.clone())).map_err(|_| {
            CliError::Usage(format!(
                "{cause} is not a cause: use implementation, spec_gap, test_gap or environment"
            ))
        })?;
    if ids.is_empty() {
        return Err(CliError::Usage("name at least one finding".to_string()));
    }
    let ids = ids
        .iter()
        .map(|id| {
            id.parse::<i64>()
                .map(FindingId)
                .map_err(|_| CliError::Usage(format!("{id} is not a finding id")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((ids, cause))
}

pub(super) fn finding_command(command: &Command, store: &Store) -> Result<Output, CliError> {
    let Command::Finding {
        command:
            FindingCommand::Cause {
                ids_then_cause,
                decision,
                text,
                by,
            },
    } = command
    else {
        return Err(not_this_command(command));
    };
    let (findings, cause) = ids_and_cause(ids_then_cause)?;
    let reason = match (decision, text) {
        (Some(decision), _) => CauseReason::Decision(decision),
        (None, Some(text)) => CauseReason::Text(text),
        (None, None) => {
            return Err(CliError::Usage(
                "give the reason: --decision D-<ticket>-<n>, or --text".to_string(),
            ));
        }
    };
    let by = named(by)?;
    let set = store.set_finding_causes(&findings, cause, reason, by)?;
    let ids: Vec<String> = set.findings.iter().map(ToString::to_string).collect();
    let mut said = format!(
        "findings {} on {} take the cause {} under {}",
        ids.join(", "),
        set.ticket,
        set.cause,
        set.ruling
    );
    if set.lifted {
        said.push_str(&format!(
            "; no environment finding is left, so {} may run again",
            set.ticket
        ));
    }
    Output::new(set, said)
}
