//! `yard search` and `yard query`: looking up what is not in a session's
//! context (`docs/design/roles.md`, section 10).
//!
//! Holds: The commands over search and query.
//!
//! Edit it for: `yard search`, `yard query`, `yard query --schema`
//! (`docs/design/roles.md`, section 10).

use super::{CliError, Output, escape};
use crate::store::{QUERY_ROWS, QueryTable, SearchFilter, Store, age_words};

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

const CELL_BYTES: usize = 200;
const OUTPUT_BYTES: usize = 4000;

/// Cut only at UTF-8 boundaries, returning the bytes left out.
fn cut(text: &str, limit: usize) -> (&str, usize) {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], text.len() - end)
}

pub(super) fn query(
    store: &Store,
    select: Option<&str>,
    schema: bool,
    full: bool,
) -> Result<Output, CliError> {
    match (select, schema) {
        (None, true) => {
            let tables = store.query_schema()?;
            let text = tables
                .iter()
                .map(QueryTable::line)
                .collect::<Vec<_>>()
                .join("\n");
            Output::new(tables, text)
        }
        (Some(select), false) => {
            let rows = store.query(select)?;
            let mut omitted_bytes = 0;
            let mut omitted_rows = 0;
            let mut lines = Vec::new();
            let header = rows.columns.join("\t");
            let (header, omitted) = cut(&header, if full { usize::MAX } else { OUTPUT_BYTES });
            omitted_bytes += omitted;
            lines.push(header.to_string());
            let mut used = header.len();
            for (index, row) in rows.rows.iter().enumerate() {
                let mut row_omitted = 0;
                let line = row
                    .iter()
                    .map(|value| {
                        let text = match value {
                            serde_json::Value::Null => "NULL".to_string(),
                            serde_json::Value::String(text) => escape(text),
                            other => other.to_string(),
                        };
                        let (shown, omitted) =
                            cut(&text, if full { usize::MAX } else { CELL_BYTES });
                        row_omitted += omitted;
                        if omitted > 0 {
                            format!("{shown}…")
                        } else {
                            shown.to_string()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\t");
                if !full && used + 1 + line.len() > OUTPUT_BYTES {
                    omitted_rows = rows.rows.len() - index;
                    break;
                }
                omitted_bytes += row_omitted;
                used += 1 + line.len();
                lines.push(line);
            }
            if rows.rows.is_empty() {
                lines.push("no rows".to_string());
            }
            if rows.more {
                lines.push(format!(
                    "more rows: only the first {QUERY_ROWS} are returned; narrow the SELECT"
                ));
            }
            if omitted_bytes > 0 || omitted_rows > 0 {
                lines.push(format!("cut: {omitted_bytes} bytes from cells or header, {omitted_rows} returned rows left out; use --full"));
            }
            Output::new(rows, lines.join("\n"))
        }
        _ => Err(CliError::Usage(
            "give one SELECT, or --schema alone".to_string(),
        )),
    }
}
