//! A table's columns and rows, and its `pick`: the rows it shows for each
//! bar of a chart beside it (`docs/design/pages.md`, "A table that follows a
//! chart").
//!
//! Edit it for: what a table's columns, rows and `pick` must pass. Filling
//! them is in `fill.rs`.

use super::{Column, Page, Part, Refusal, Row, id, query, refusal, size};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// The most bars a `pick` holds rows for, as many as a chart has bars.
pub(super) const PICK_NAMES: usize = 64;
/// The most rows a table holds, and a `pick` over all its bars.
const ROWS: usize = 2000;

/// What a table shows while a bar of `chart` is pressed: written as `rows`
/// by the bar's name, or read from `query` and grouped by its column `key`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pick {
    pub chart: String,
    pub columns: Vec<Column>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<BTreeMap<String, Vec<Row>>>,
}

/// Check `columns`, and give their ids.
pub(super) fn check_columns<'a>(
    columns: &'a [Column],
    path: &str,
    out: &mut Vec<Refusal>,
) -> HashSet<&'a str> {
    size(columns.len(), 1, 16, path, out);
    let mut names = HashSet::new();
    for (j, c) in columns.iter().enumerate() {
        let loc = format!("{path}[{j}].id");
        id(&c.id, &loc, out);
        if !names.insert(c.id.as_str()) {
            out.push(refusal(&loc, "duplicate id"));
        }
    }
    names
}

/// Check that each of `rows` fits columns with the ids `names`, of which
/// there are `width`.
fn check_cells(
    rows: &[Row],
    names: &HashSet<&str>,
    width: usize,
    path: &str,
    out: &mut Vec<Refusal>,
) {
    for (j, row) in rows.iter().enumerate() {
        match row {
            Row::Array(a) if a.len() != width => {
                out.push(refusal(&format!("{path}[{j}]"), "row must match columns"))
            }
            Row::Object(m) if m.keys().any(|k| !names.contains(k.as_str())) => {
                out.push(refusal(&format!("{path}[{j}]"), "unknown column"))
            }
            _ => (),
        }
    }
}

/// Check a table's own written `rows`.
pub(super) fn check_rows(
    rows: &[Row],
    names: &HashSet<&str>,
    width: usize,
    path: &str,
    out: &mut Vec<Refusal>,
) {
    size(rows.len(), 0, ROWS, path, out);
    check_cells(rows, names, width, path, out);
}

/// Check the `pick` at `path` of a table in the list `parts`, whose own rows
/// come from a query when `queried`.
pub(super) fn check_pick(
    pick: &Pick,
    parts: &[Part],
    queried: bool,
    path: &str,
    queries: &BTreeMap<String, String>,
    out: &mut Vec<Refusal>,
) {
    let chart = |part: &Part| matches!(part, Part::BarChart { id, .. } if *id == pick.chart);
    if !parts.iter().any(chart) {
        out.push(refusal(
            &format!("{path}.chart"),
            "must be the id of a bar_chart in the same list of parts",
        ));
    }
    let names = check_columns(&pick.columns, &format!("{path}.columns"), out);
    match (&pick.query, &pick.key, &pick.rows) {
        (Some(name), Some(_), None) => {
            query(name, &format!("{path}.query"), queries, out);
            if !queried {
                out.push(refusal(path, "a query needs a table filled with from"));
            }
        }
        (None, None, Some(rows)) => {
            let at = format!("{path}.rows");
            if queried {
                out.push(refusal(path, "rows need a table with written rows"));
            }
            size(rows.len(), 0, PICK_NAMES, &at, out);
            let total: usize = rows.values().map(Vec::len).sum();
            if total > ROWS {
                out.push(refusal(&at, "at most 2000 rows over all names"));
            }
            for (name, rows) in rows {
                let at = format!("{at}.{name}");
                check_cells(rows, &names, pick.columns.len(), &at, out);
            }
        }
        _ => out.push(refusal(path, "provide query and key, or rows, not both")),
    }
}

/// Refuse to publish a page with a `pick`: every installed app refuses a
/// whole page that holds a key it does not know.
///
/// Before this is lifted, `Store::redacted_page` must redact a `pick`'s bar
/// names too: they are keys, and it redacts values only.
pub(crate) fn publishable(page: &Page) -> Result<(), String> {
    match find_pick(&page.parts, "parts") {
        None => Ok(()),
        Some(path) => Err(format!(
            "{path}: installed apps cannot show a page with pick yet, so it is only checked and filled"
        )),
    }
}

fn find_pick(parts: &[Part], path: &str) -> Option<String> {
    parts.iter().enumerate().find_map(|(i, part)| {
        let p = format!("{path}[{i}]");
        match part {
            Part::Table { pick: Some(_), .. } => Some(format!("{p}.pick")),
            Part::Fold { parts, .. } => find_pick(parts, &format!("{p}.parts")),
            Part::Timeline { items, .. } => items
                .iter()
                .flatten()
                .enumerate()
                .find_map(|(j, e)| find_pick(&e.parts, &format!("{p}.items[{j}].parts"))),
            _ => None,
        }
    })
}
