//! `yard search` and `yard query`: looking up what is not in a session's
//! context (`docs/design/roles.md`, section 10).
//!
//! Holds: The commands over search and query.
//!
//! Edit it for: `yard search`, `yard query`, `yard query --schema`
//! (`docs/design/roles.md`, section 10).

use super::{CliError, Output, escape};
use crate::store::{QUERY_ROWS, SearchFilter, Store, age_words};

pub(super) fn search(
    store: &Store,
    words: &str,
    filter: &SearchFilter,
) -> Result<Output, CliError> {
    let now = store.now();
    let hits = store.search(words, filter)?;
    let text = match hits.is_empty() {
        true => "nothing found".to_string(),
        false => hits
            .iter()
            .map(|hit| {
                let ticket = hit
                    .ticket
                    .map_or(String::new(), |ticket| format!(" {ticket}"));
                format!(
                    "{} {} {}{ticket} {} ago: {}",
                    hit.name,
                    hit.kind,
                    hit.role.as_deref().unwrap_or("-"),
                    age_words(now.0 - hit.at.0),
                    escape(&hit.snippet)
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
    };
    Output::new(hits, text)
}

pub(super) fn query(store: &Store, select: Option<&str>, schema: bool) -> Result<Output, CliError> {
    match (select, schema) {
        (None, true) => {
            let tables = store.query_schema()?;
            let text = tables
                .iter()
                .map(|table| format!("{}: {}", table.name, table.columns.join(", ")))
                .collect::<Vec<_>>()
                .join("\n");
            Output::new(tables, text)
        }
        (Some(select), false) => {
            let rows = store.query(select)?;
            let mut lines = vec![rows.columns.join("\t")];
            lines.extend(rows.rows.iter().map(|row| {
                row.iter()
                    .map(|value| match value {
                        serde_json::Value::Null => "NULL".to_string(),
                        serde_json::Value::String(text) => escape(text),
                        other => other.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join("\t")
            }));
            match (rows.rows.len(), rows.more) {
                (0, _) => lines.push("no rows".to_string()),
                (_, true) => lines.push(format!(
                    "more rows: only the first {QUERY_ROWS} are shown; narrow the SELECT"
                )),
                _ => {}
            }
            Output::new(rows, lines.join("\n"))
        }
        _ => Err(CliError::Usage(
            "give one SELECT, or --schema alone".to_string(),
        )),
    }
}
