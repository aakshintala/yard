//! The version-one page format and its validation, without running queries.
//!
//! The app and future page commands share these structures. See
//! `docs/design/pages.md` for the approved format and limits.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub v: u8,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub queries: BTreeMap<String, String>,
    /// Rows that parts share through `of`, by name. Left out when empty:
    /// installed apps refuse a key they do not know.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub data: BTreeMap<String, SharedRows>,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Format {
    Money,
    Number,
    Percent,
    Duration,
    Time,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Figure {
    Text(String),
    Number(f64),
    Query(QueryColumn),
    Shared(SharedSum),
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryColumn {
    pub query: String,
    pub column: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Trend {
    Values(Vec<f64>),
    Query(QueryColumn),
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stat {
    pub label: String,
    pub value: Figure,
    pub hint: Option<String>,
    pub format: Option<Format>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trend: Option<Trend>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bar {
    pub name: String,
    pub value: f64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Series {
    pub name: String,
    pub values: Vec<f64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuerySeries {
    pub name: String,
    pub column: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BarFrom {
    pub query: String,
    pub name: String,
    pub value: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum BarSource {
    Single(BarFrom),
    Stacked(LineFrom),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineFrom {
    pub query: String,
    pub label: String,
    pub series: Vec<QuerySeries>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableFrom {
    pub query: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineFrom {
    pub query: String,
    pub when: String,
    pub title: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnKind {
    Text,
    Number,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Column {
    pub id: String,
    pub title: String,
    pub kind: Option<ColumnKind>,
    pub width: Option<f64>,
    pub format: Option<Format>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Cell {
    String(String),
    Number(f64),
    Bool(bool),
    Null(()),
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Row {
    Array(Vec<Cell>),
    Object(BTreeMap<String, Cell>),
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub when: String,
    pub title: String,
    #[serde(default)]
    pub parts: Vec<Part>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Part {
    Empty {
        title: String,
        text: Option<String>,
    },
    Heading {
        text: String,
    },
    Text {
        text: String,
    },
    Note {
        text: String,
    },
    Markdown {
        text: String,
    },
    Code {
        text: String,
        lang: Option<String>,
    },
    Fold {
        id: String,
        title: String,
        open: Option<bool>,
        parts: Vec<Part>,
    },
    Stats {
        items: Vec<Stat>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<bool>,
    },
    BarChart {
        id: String,
        label: Option<String>,
        horizontal: Option<bool>,
        bars: Option<Vec<Bar>>,
        labels: Option<Vec<String>>,
        series: Option<Vec<Series>>,
        from: Option<BarSource>,
        format: Option<Format>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        of: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sum: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        split: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<bool>,
    },
    DonutChart {
        id: String,
        label: Option<String>,
        slices: Option<Vec<Bar>>,
        from: Option<BarFrom>,
        format: Option<Format>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        of: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sum: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<bool>,
    },
    LineChart {
        id: String,
        label: Option<String>,
        labels: Option<Vec<String>>,
        series: Option<Vec<Series>>,
        from: Option<LineFrom>,
        format: Option<Format>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        of: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sum: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        split: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<bool>,
    },
    Table {
        id: String,
        columns: Vec<Column>,
        rows: Option<Vec<Row>>,
        from: Option<TableFrom>,
        search: Option<bool>,
        filters: Option<Vec<String>>,
        sort: Option<bool>,
        group: Option<String>,
        totals: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        of: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<bool>,
    },
    Diff {
        id: String,
        path: Option<String>,
        old: String,
        new: String,
    },
    Timeline {
        items: Option<Vec<Event>>,
        from: Option<TimelineFrom>,
    },
    Graph {
        id: String,
        nodes: Vec<Node>,
        edges: Vec<Edge>,
    },
}

/// A refusal with a location in the input and a reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub path: String,
    pub reason: String,
}

#[cfg(test)]
mod fill_tests;

mod fill;
pub(crate) mod html;
mod shared;
#[cfg(test)]
mod shared_tests;
mod text;
pub use fill::{fill, fill_as};
pub(crate) use fill::{fill_with, run_all};
pub(crate) use shared::draws;
pub use shared::{SharedRows, SharedSum, unlinked};
pub use text::plain_text;

/// Parse and validate a page without evaluating its queries.
pub fn parse(input: &[u8]) -> Result<Page, Vec<Refusal>> {
    if input.len() > 512 * 1024 {
        return Err(vec![refusal("$", "file exceeds 512 KiB")]);
    }
    let value: serde_json::Value = serde_json::from_slice(input)
        .map_err(|e| vec![refusal("$", &format!("invalid JSON: {e}"))])?;
    let mut errors = Vec::new();
    strings(&value, "$", &mut errors);
    if let Some(parts) = value.get("parts").and_then(|p| p.as_array()) {
        structural_parts(parts, "parts", &mut errors);
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let page: Page = serde_json::from_value(value)
        .map_err(|e| vec![refusal("$", &format!("invalid page: {e}"))])?;
    if page.v != 1 {
        errors.push(refusal("v", "version must be 1"));
    }
    check_queries(&page.queries, &mut errors);
    shared::check_data(&page, &mut errors);
    let mut count = 0;
    validate_parts(&page.parts, "parts", 1, &page, &mut count, &mut errors);
    if count > 256 {
        errors.push(refusal("parts", "at most 256 parts"));
    }
    if errors.is_empty() {
        Ok(page)
    } else {
        Err(errors)
    }
}
fn check_queries(queries: &BTreeMap<String, String>, errors: &mut Vec<Refusal>) {
    if queries.len() > 10 {
        errors.push(refusal("queries", "at most 10 queries"));
    }
    for (name, query) in queries {
        if !one_select(query) {
            errors.push(refusal(
                &format!("queries.{name}"),
                "query must be one SELECT",
            ));
        }
    }
}
// A semicolon in a quoted SQLite string or identifier is not a statement separator.
// Queries are still run through the normal read-only query path when filling.
fn one_select(query: &str) -> bool {
    let q = query.trim();
    if !yard_store::store::starts_a_select(q) {
        return false;
    }
    let bytes = q.as_bytes();
    let mut quote = None;
    let mut ended = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(end) = quote {
            if b == end {
                if end != b']' && bytes.get(i + 1) == Some(&end) {
                    i += 1;
                } else {
                    quote = None;
                }
            }
        } else if bytes.get(i..i + 2) == Some(b"--") {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        } else if bytes.get(i..i + 2) == Some(b"/*") {
            i += 2;
            while i + 1 < bytes.len() && &bytes[i..i + 2] != b"*/" {
                i += 1;
            }
            if i + 1 >= bytes.len() {
                return true;
            }
            i += 2;
            continue;
        } else if ended {
            if !b.is_ascii_whitespace() {
                return false;
            }
        } else {
            match b {
                b'\'' | b'"' | b'`' => quote = Some(b),
                b'[' => quote = Some(b']'),
                b';' => ended = true,
                _ => (),
            }
        }
        i += 1;
    }
    quote.is_none()
}
fn structural_parts(parts: &[serde_json::Value], path: &str, out: &mut Vec<Refusal>) {
    for (i, part) in parts.iter().enumerate() {
        let loc = format!("{path}[{i}]");
        let before = out.len();
        if let Some(children) = part.get("parts").and_then(|v| v.as_array()) {
            structural_parts(children, &format!("{loc}.parts"), out);
        }
        if let Some(items) = part.get("items").and_then(|v| v.as_array()) {
            for (j, item) in items.iter().enumerate() {
                if let Some(children) = item.get("parts").and_then(|v| v.as_array()) {
                    structural_parts(children, &format!("{loc}.items[{j}].parts"), out);
                }
            }
        }
        if out.len() == before
            && let Err(e) = serde_json::from_value::<Part>(part.clone())
        {
            out.push(refusal(&loc, &format!("invalid part: {e}")));
        }
    }
}
fn refusal(path: &str, reason: &str) -> Refusal {
    Refusal {
        path: path.into(),
        reason: reason.into(),
    }
}
fn strings(v: &serde_json::Value, path: &str, out: &mut Vec<Refusal>) {
    match v {
        serde_json::Value::String(s) if s.len() > 16384 => {
            out.push(refusal(path, "string exceeds 16 KiB"))
        }
        serde_json::Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                strings(v, &format!("{path}[{i}]"), out);
            }
        }
        serde_json::Value::Object(m) => {
            for (k, v) in m {
                if k.len() > 16384 {
                    out.push(refusal(path, "string exceeds 16 KiB"));
                }
                strings(v, &format!("{path}.{k}"), out);
            }
        }
        _ => (),
    }
}
fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}
fn id(s: &str, path: &str, out: &mut Vec<Refusal>) {
    if !valid_id(s) {
        out.push(refusal(path, "invalid id"));
    }
}
fn query(q: &str, path: &str, queries: &BTreeMap<String, String>, out: &mut Vec<Refusal>) {
    if !queries.contains_key(q) {
        out.push(refusal(path, "unknown query"));
    }
}
fn size(n: usize, min: usize, max: usize, path: &str, out: &mut Vec<Refusal>) {
    if n < min || n > max {
        out.push(refusal(path, &format!("must contain {min} to {max} items")));
    }
}
fn source(a: bool, b: bool, path: &str, out: &mut Vec<Refusal>) {
    if a == b {
        out.push(refusal(path, "provide figures or from, not both"));
    }
}
fn validate_parts(
    parts: &[Part],
    path: &str,
    depth: usize,
    page: &Page,
    count: &mut usize,
    out: &mut Vec<Refusal>,
) {
    let queries = &page.queries;
    if depth > 8 && !parts.is_empty() {
        out.push(refusal(path, "parts exceed 8 levels"));
    }
    *count += parts.len();
    let mut ids = HashSet::new();
    for (i, part) in parts.iter().enumerate() {
        let p = format!("{path}[{i}]");
        let part_id = match part {
            Part::Fold { id, .. }
            | Part::BarChart { id, .. }
            | Part::DonutChart { id, .. }
            | Part::LineChart { id, .. }
            | Part::Table { id, .. }
            | Part::Diff { id, .. }
            | Part::Graph { id, .. } => Some(id),
            _ => None,
        };
        if let Some(name) = part_id {
            id(name, &format!("{p}.id"), out);
            if !ids.insert(name) {
                out.push(refusal(&format!("{p}.id"), "duplicate id"));
            }
        }
        // One that reads shared rows is refused there for having its own.
        let shares = shared::check_part(part, &p, page, out);
        match part {
            Part::Fold { parts, .. } => {
                validate_parts(parts, &format!("{p}.parts"), depth + 1, page, count, out)
            }
            Part::Stats { items, .. } => {
                let written = items
                    .iter()
                    .any(|item| matches!(item.value, Figure::Text(_) | Figure::Number(_)));
                let queried = items
                    .iter()
                    .any(|item| matches!(item.value, Figure::Query(_)));
                if written && queried {
                    out.push(refusal(&p, "provide figures or queries, not both"));
                }
                size(items.len(), 1, 8, &format!("{p}.items"), out);
                for (j, item) in items.iter().enumerate() {
                    match &item.trend {
                        Some(Trend::Values(values)) => {
                            size(values.len(), 0, 64, &format!("{p}.items[{j}].trend"), out)
                        }
                        Some(Trend::Query(q)) => query(
                            &q.query,
                            &format!("{p}.items[{j}].trend.query"),
                            queries,
                            out,
                        ),
                        None => (),
                    }
                    if let Figure::Query(q) = &item.value {
                        query(
                            &q.query,
                            &format!("{p}.items[{j}].value.query"),
                            queries,
                            out,
                        );
                    }
                }
            }
            Part::BarChart {
                bars,
                labels,
                series,
                from,
                ..
            } => {
                let stacked = labels.is_some() || series.is_some();
                if !shares {
                    source(bars.is_some() || stacked, from.is_some(), &p, out);
                }
                if bars.is_some() && stacked {
                    out.push(refusal(&p, "provide bars or labels and series, not both"));
                }
                if let Some(bars) = bars {
                    size(bars.len(), 1, 64, &format!("{p}.bars"), out);
                }
                if stacked && (labels.is_none() || series.is_none()) {
                    out.push(refusal(&p, "labels and series are required together"));
                }
                if let Some(labels) = labels {
                    size(labels.len(), 0, 64, &format!("{p}.labels"), out);
                }
                if let Some(series) = series {
                    size(series.len(), 1, 8, &format!("{p}.series"), out);
                    for (j, s) in series.iter().enumerate() {
                        let at = format!("{p}.series[{j}].values");
                        size(s.values.len(), 0, 64, &at, out);
                        if labels.as_ref().is_some_and(|l| l.len() != s.values.len()) {
                            out.push(refusal(&at, "values must match labels"));
                        }
                        if s.values.iter().any(|v| *v < 0.0) {
                            out.push(refusal(&at, "stacked values must be nonnegative"));
                        }
                    }
                }
                if let Some(f) = from {
                    match f {
                        BarSource::Single(f) => {
                            query(&f.query, &format!("{p}.from.query"), queries, out)
                        }
                        BarSource::Stacked(f) => {
                            query(&f.query, &format!("{p}.from.query"), queries, out);
                            size(f.series.len(), 1, 8, &format!("{p}.from.series"), out);
                        }
                    }
                }
            }
            Part::DonutChart { slices, from, .. } => {
                if !shares {
                    source(slices.is_some(), from.is_some(), &p, out);
                }
                if let Some(slices) = slices {
                    size(slices.len(), 0, 8, &format!("{p}.slices"), out);
                    for (j, slice) in slices.iter().enumerate() {
                        if !slice.value.is_finite() || slice.value < 0.0 {
                            out.push(refusal(
                                &format!("{p}.slices[{j}].value"),
                                "value must be finite and nonnegative",
                            ));
                        }
                    }
                }
                if let Some(f) = from {
                    query(&f.query, &format!("{p}.from.query"), queries, out);
                }
            }
            Part::LineChart {
                labels,
                series,
                from,
                ..
            } => {
                let written = labels.is_some() || series.is_some();
                if !shares {
                    source(written, from.is_some(), &p, out);
                }
                if written && (labels.is_none() || series.is_none()) {
                    out.push(refusal(&p, "labels and series are required together"));
                }
                if let Some(labels) = labels {
                    size(labels.len(), 0, 64, &format!("{p}.labels"), out);
                }
                if let Some(series) = series {
                    size(series.len(), 1, 8, &format!("{p}.series"), out);
                    for (j, s) in series.iter().enumerate() {
                        size(
                            s.values.len(),
                            0,
                            64,
                            &format!("{p}.series[{j}].values"),
                            out,
                        );
                        if labels
                            .as_ref()
                            .is_some_and(|l| !l.is_empty() && l.len() != s.values.len())
                        {
                            out.push(refusal(
                                &format!("{p}.series[{j}].values"),
                                "values must match labels",
                            ));
                        }
                    }
                }
                if let Some(f) = from {
                    query(&f.query, &format!("{p}.from.query"), queries, out);
                    size(f.series.len(), 1, 8, &format!("{p}.from.series"), out);
                }
            }
            Part::Table {
                columns,
                rows,
                from,
                filters,
                group,
                totals,
                ..
            } => {
                if !shares {
                    source(rows.is_some(), from.is_some(), &p, out);
                }
                size(columns.len(), 1, 16, &format!("{p}.columns"), out);
                let mut names = HashSet::new();
                for (j, c) in columns.iter().enumerate() {
                    let loc = format!("{p}.columns[{j}].id");
                    id(&c.id, &loc, out);
                    if !names.insert(c.id.as_str()) {
                        out.push(refusal(&loc, "duplicate id"));
                    }
                }
                if let Some(rows) = rows {
                    size(rows.len(), 0, 2000, &format!("{p}.rows"), out);
                    for (j, row) in rows.iter().enumerate() {
                        match row {
                            Row::Array(a) if a.len() != columns.len() => out
                                .push(refusal(&format!("{p}.rows[{j}]"), "row must match columns")),
                            Row::Object(m) if m.keys().any(|k| !names.contains(k.as_str())) => {
                                out.push(refusal(&format!("{p}.rows[{j}]"), "unknown column"))
                            }
                            _ => (),
                        }
                    }
                }
                if let Some(f) = from {
                    query(&f.query, &format!("{p}.from.query"), queries, out);
                }
                for (key, refs) in [("filters", filters.as_ref()), ("totals", totals.as_ref())] {
                    if let Some(refs) = refs {
                        for (j, r) in refs.iter().enumerate() {
                            if !names.contains(r.as_str()) {
                                out.push(refusal(&format!("{p}.{key}[{j}]"), "unknown column"));
                            } else if key == "totals"
                                && !columns.iter().any(|c| {
                                    c.id == *r && matches!(c.kind, Some(ColumnKind::Number))
                                })
                            {
                                out.push(refusal(
                                    &format!("{p}.{key}[{j}]"),
                                    "total requires a number column",
                                ));
                            }
                        }
                    }
                }
                if let Some(g) = group
                    && !names.contains(g.as_str())
                {
                    out.push(refusal(&format!("{p}.group"), "unknown column"));
                }
            }
            Part::Timeline { items, from } => {
                source(items.is_some(), from.is_some(), &p, out);
                if let Some(items) = items {
                    size(items.len(), 1, 40, &format!("{p}.items"), out);
                    for (j, e) in items.iter().enumerate() {
                        validate_parts(
                            &e.parts,
                            &format!("{p}.items[{j}].parts"),
                            depth + 1,
                            page,
                            count,
                            out,
                        );
                    }
                }
                if let Some(f) = from {
                    query(&f.query, &format!("{p}.from.query"), queries, out);
                }
            }
            Part::Graph { nodes, edges, .. } => {
                size(nodes.len(), 1, 12, &format!("{p}.nodes"), out);
                size(edges.len(), 0, 18, &format!("{p}.edges"), out);
                let mut names = HashSet::new();
                for (j, n) in nodes.iter().enumerate() {
                    let loc = format!("{p}.nodes[{j}].id");
                    id(&n.id, &loc, out);
                    if !names.insert(n.id.as_str()) {
                        out.push(refusal(&loc, "duplicate id"));
                    }
                }
                for (j, e) in edges.iter().enumerate() {
                    for (key, end) in [("from", &e.from), ("to", &e.to)] {
                        if !names.contains(end.as_str()) {
                            out.push(refusal(&format!("{p}.edges[{j}].{key}"), "unknown node"));
                        }
                    }
                }
            }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_part_checks_and_has_plain_text() {
        let page = parse(br#"{"v":1,"title":"Report","parts":[{"type":"empty","title":"No runs","text":"Try later"},{"type":"empty","title":"Nothing"}]}"#).unwrap();
        assert_eq!(
            plain_text(&page).unwrap(),
            "Report\nNo runs\nTry later\nNothing"
        );
        for part in [
            r#"{"type":"empty","text":"Missing title"}"#,
            r#"{"type":"empty","title":"No runs","query":"q"}"#,
        ] {
            let input = format!(r#"{{"v":1,"title":"Report","parts":[{part}]}}"#);
            assert!(parse(input.as_bytes()).is_err());
        }
    }
    #[test]
    fn text_form_includes_written_figures_and_query_names() {
        let input = br#"{"v":1,"title":"Spending","queries":{"cost":"SELECT 1"},"parts":[{"type":"text","text":"Report"},{"type":"stats","items":[{"label":"Total","value":{"query":"cost","column":"amount"}}]},{"type":"bar_chart","id":"written","bars":[{"name":"A","value":12}]}]}"#;
        let text = plain_text(&parse(input).unwrap()).unwrap();
        for expected in [
            "Spending",
            "Report",
            "Total",
            "Filled by query: cost",
            "A",
            "12",
        ] {
            assert!(text.contains(expected), "{text}");
        }
        assert!(!text.contains("SELECT"));
    }
    #[test]
    fn table_cells_named_query_and_type_are_not_query_sources() {
        let input = br#"{"v":1,"title":"Report","parts":[{"type":"fold","id":"f","title":"Nested","parts":[{"type":"table","id":"t","columns":[{"id":"type","title":"Type"},{"id":"query","title":"Query"}],"rows":[{"type":"alpha","query":"words"},{"type":12,"query":23},{"type":true,"query":false}]}]}]}"#;
        let text = plain_text(&parse(input).unwrap()).unwrap();
        for expected in ["alpha | words", "12 | 23", "true | false"] {
            assert!(text.contains(expected), "{text}");
        }
        assert!(!text.contains("Filled by query:"), "{text}");
    }
    #[test]
    fn shared_examples() {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages");
        for entry in std::fs::read_dir(base.join("good")).unwrap() {
            let path = entry.unwrap().path();
            let input = std::fs::read(&path).unwrap();
            assert!(
                parse(&input).is_ok(),
                "{}: {:?}",
                path.display(),
                parse(&input)
            );
        }
        for entry in std::fs::read_dir(base.join("bad")).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let reason = std::fs::read_to_string(path.with_extension("reason")).unwrap();
            let errors = parse(&std::fs::read(&path).unwrap()).unwrap_err();
            assert!(
                errors.iter().any(|e| e.reason.contains(reason.trim())),
                "{}: {errors:?}",
                path.display()
            );
        }
    }
    #[test]
    fn rejects_bad_parts_with_locations_and_limits() {
        let cases = [
            (
                r#"{"v":1,"title":"x","parts":[{"type":"fold","id":"f","title":"F","parts":[{"type":"text","text":"x","oops":true}]}]}"#,
                "parts[0].parts[0]",
                "unknown field",
            ),
            (
                r#"{"v":1,"title":"x","parts":[{"type":"graph","id":"g","nodes":[{"id":"a","title":"A","x":1}],"edges":[]}]}"#,
                "parts[0]",
                "unknown field",
            ),
            (
                r#"{"v":1,"title":"x","queries":{"q":"SELECT 1"},"parts":[{"type":"stats","items":[{"label":"A","value":1},{"label":"B","value":{"query":"q","column":"b"}}]}]}"#,
                "parts[0]",
                "not both",
            ),
            (
                r#"{"v":1,"title":"x","parts":[{"type":"line_chart","id":"g","labels":["a","b"],"series":[{"name":"s","values":[1]}]}]}"#,
                "parts[0].series[0].values",
                "match labels",
            ),
            (
                r#"{"v":1,"title":"x","parts":[{"type":"table","id":"t","columns":[{"id":"a","title":"A"}],"rows":[],"filters":["b"]}]}"#,
                "parts[0].filters[0]",
                "unknown column",
            ),
        ];
        for (input, path, reason) in cases {
            let errors = parse(input.as_bytes()).unwrap_err();
            assert!(
                errors
                    .iter()
                    .any(|e| e.path == path && e.reason.contains(reason)),
                "{errors:?}"
            );
        }
        let mut nested = r#"{"type":"text","text":"x"}"#.to_string();
        for _ in 0..8 {
            nested = format!(r#"{{"type":"fold","id":"f","title":"F","parts":[{nested}]}}"#);
        }
        let input = format!(r#"{{"v":1,"title":"x","parts":[{nested}]}}"#);
        assert!(
            parse(input.as_bytes())
                .unwrap_err()
                .iter()
                .any(|e| e.reason.contains("8 levels"))
        );
        let input = format!(
            r#"{{"v":1,"title":"x","parts":[{{"type":"graph","id":"g","nodes":[{}],"edges":[]}}]}}"#,
            (0..13)
                .map(|i| format!(r#"{{"id":"n{i}","title":"N"}}"#))
                .collect::<Vec<_>>()
                .join(",")
        );
        assert!(
            parse(input.as_bytes())
                .unwrap_err()
                .iter()
                .any(|e| e.reason.contains("12 items"))
        );
        assert!(one_select("SELECT ';' AS value;"));
        assert!(!one_select("SELECT 1; SELECT 2"));
    }
    #[test]
    fn query_prefixes_and_statement_boundaries() {
        let check = |query: &str| {
            let page =
                serde_json::json!({"v": 1, "title": "query", "queries": {"q": query}, "parts": []});
            parse(page.to_string().as_bytes()).is_ok()
        };
        for query in [
            "WITH x AS (SELECT 1 AS a) SELECT a FROM x",
            "-- leading comment\n/* another */ WITH x AS (SELECT 1 AS a) SELECT a FROM x",
            "/* comment */ SELECT 1",
            "WITH RECURSIVE days(d) AS (SELECT date('2026-01-01') UNION ALL SELECT date(d, '+1 day') FROM days WHERE d < '2026-01-03') SELECT d FROM days",
        ] {
            assert!(check(query), "{query}");
        }
        for query in [
            "WITH x AS (SELECT 1) SELECT 1; SELECT 2",
            "-- comment\nWITH x AS (SELECT 1) SELECT 1; /* comment */ SELECT 2",
            "VALUES (1)",
        ] {
            assert!(!check(query), "{query}");
        }
    }
    #[test]
    fn query_comments_do_not_change_statement_boundaries() {
        assert!(one_select("SELECT 1 -- don't"));
        assert!(!one_select("SELECT 1 -- '\n; SELECT 2 -- '"));
        assert!(one_select("SELECT 1; /* '; SELECT 2 */ -- done"));
        assert!(!one_select("SELECT 1 /* ' */; SELECT 2"));
    }
    #[test]
    fn donut_checks_sources_limits_and_plain_text() {
        let wrap = |part: &str| {
            format!(r#"{{"v":1,"title":"Shares","queries":{{"q":"SELECT 1"}},"parts":[{part}]}}"#)
        };
        let written = wrap(
            r#"{"type":"donut_chart","id":"share","slices":[{"name":"Used","value":3},{"name":"Left","value":1}]}"#,
        );
        let page = parse(written.as_bytes()).unwrap();
        let text = plain_text(&page).unwrap();
        assert!(text.contains("Used: 3 (75%)"));
        assert!(text.contains("Left: 1 (25%)"));
        let query = wrap(
            r#"{"type":"donut_chart","id":"share","from":{"query":"q","name":"n","value":"v"}}"#,
        );
        assert!(
            plain_text(&parse(query.as_bytes()).unwrap())
                .unwrap()
                .contains("Filled by query: q")
        );
        for bad in [
            r#"{"type":"donut_chart","id":"share","slices":[{"name":"bad","value":-1}]}"#.to_string(),
            r#"{"type":"donut_chart","id":"share","slices":[],"from":{"query":"q","name":"n","value":"v"}}"#.to_string(),
            format!(r#"{{"type":"donut_chart","id":"share","slices":[{}]}}"#, [r#"{"name":"x","value":1}"#; 9].join(",")),
        ] {
            assert!(parse(wrap(&bad).as_bytes()).is_err(), "{bad}");
        }
        let eight = format!(
            r#"{{"type":"donut_chart","id":"share","slices":[{}]}}"#,
            [r#"{"name":"x","value":1}"#; 8].join(",")
        );
        assert!(parse(wrap(&eight).as_bytes()).is_ok());
        for slices in [r#"[]"#, r#"[{"name":"none","value":0}]"#] {
            let part = format!(r#"{{"type":"donut_chart","id":"share","slices":{slices}}}"#);
            let page = parse(wrap(&part).as_bytes()).unwrap();
            assert_eq!(plain_text(&page).unwrap(), "Shares\nshare\nNo figures");
        }
    }
    #[test]
    fn stacked_bars_check_forms_and_limits() {
        let page = |part: serde_json::Value| {
            serde_json::json!({"v":1,"title":"x","queries":{"q":"SELECT 1"},"parts":[part]})
                .to_string()
        };
        let good = serde_json::json!({"type":"bar_chart","id":"b","labels":["Mon","Tue"],"series":[{"name":"A","values":[1,2]}]});
        let parsed = parse(page(good.clone()).as_bytes()).unwrap();
        assert!(plain_text(&parsed).unwrap().contains("A: 1 | 2"));
        let query = serde_json::json!({"type":"bar_chart","id":"b","from":{"query":"q","label":"day","series":[{"name":"A","column":"a"}]}});
        assert!(
            plain_text(&parse(page(query.clone()).as_bytes()).unwrap())
                .unwrap()
                .contains("Filled by query: q")
        );
        let mut cases = Vec::new();
        let mut x = good.clone();
        x["bars"] = serde_json::json!([{ "name":"a", "value":1 }]);
        cases.push(x);
        let mut x = good.clone();
        x["from"] = query["from"].clone();
        cases.push(x);
        let mut x = good.clone();
        x.as_object_mut().unwrap().remove("labels");
        cases.push(x);
        let mut x = good.clone();
        x["series"][0]["values"] = serde_json::json!([1]);
        cases.push(x);
        let mut x = good.clone();
        x["series"][0]["values"] = serde_json::json!([1, -1]);
        cases.push(x);
        let mut boundary = good.clone();
        boundary["labels"] = serde_json::json!(vec!["d"; 64]);
        boundary["series"][0]["values"] = serde_json::json!(vec![1; 64]);
        assert!(parse(page(boundary.clone()).as_bytes()).is_ok());
        let mut too_many_labels = boundary.clone();
        too_many_labels["labels"] = serde_json::json!(vec!["d"; 65]);
        too_many_labels["series"][0]["values"] = serde_json::json!(vec![1; 65]);
        let errors = parse(page(too_many_labels).as_bytes()).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|e| e.path == "parts[0].labels" && e.reason.contains("64 items")),
            "{errors:?}"
        );
        let mut too_many_values = boundary;
        too_many_values["series"][0]["values"] = serde_json::json!(vec![1; 65]);
        let errors = parse(page(too_many_values).as_bytes()).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|e| e.path == "parts[0].series[0].values" && e.reason.contains("64 items")),
            "{errors:?}"
        );
        let mut many_series = query.clone();
        many_series["from"]["series"] =
            serde_json::json!(vec![serde_json::json!({"name":"A","column":"a"}); 8]);
        assert!(parse(page(many_series.clone()).as_bytes()).is_ok());
        many_series["from"]["series"] =
            serde_json::json!(vec![serde_json::json!({"name":"A","column":"a"}); 9]);
        let errors = parse(page(many_series).as_bytes()).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|e| e.path == "parts[0].from.series" && e.reason.contains("8 items")),
            "{errors:?}"
        );
        let mut x = good.clone();
        x["series"] = serde_json::json!(vec![serde_json::json!({"name":"a","values":[1,2]}); 9]);
        cases.push(x);
        let mut x = query.clone();
        x["from"]["series"] = serde_json::json!([]);
        cases.push(x);
        for bad in cases {
            assert!(parse(page(bad.clone()).as_bytes()).is_err(), "{bad}");
        }
    }
    #[test]
    fn limits_and_unknown_properties() {
        assert!(parse(br#"{"v":1,"title":"x","parts":[],"extra":1}"#).is_err());
        assert!(parse(br#"{"v":1,"title":"x","parts":[{"type":"bar_chart","id":"x","bars":[],"from":{"query":"q","name":"n","value":"v"}}]}"#).is_err());
        let page = format!(
            "{{\"v\":1,\"title\":\"{}\",\"parts\":[]}}",
            "x".repeat(16385)
        );
        assert!(
            parse(page.as_bytes())
                .unwrap_err()
                .iter()
                .any(|e| e.reason.contains("16 KiB"))
        );
        let page = format!(
            "{{\"v\":1,\"title\":\"x\",\"parts\":[{}]}}",
            std::iter::repeat_n("{\"type\":\"text\",\"text\":\"x\"}", 257)
                .collect::<Vec<_>>()
                .join(",")
        );
        assert!(
            parse(page.as_bytes())
                .unwrap_err()
                .iter()
                .any(|e| e.reason.contains("256 parts"))
        );
    }
}
