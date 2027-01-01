//! A filled page (`yard/docs/design/pages.md`) as the app holds it, and the check it passes
//! before it is drawn. The app shares no crate with `yardd`, so the limits of its
//! `src/pages/mod.rs` are repeated here.

use std::collections::{BTreeMap, HashSet};

use serde::Deserialize;

mod shared;
pub(crate) use shared::{Hold, filters, narrows};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Page {
    v: u8,
    pub title: String,
    pub note: Option<String>,
    #[serde(default)]
    queries: BTreeMap<String, String>,
    /// Rows that parts share through `of`.
    #[serde(default)]
    data: shared::Data,
    pub parts: Vec<Part>,
    /// Set by filling; without it the page's sources have no figures yet.
    pub filled_at: Option<i64>,
    #[serde(default)]
    errors: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Format {
    Money,
    Number,
    Percent,
    Duration,
    Time,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum Figure {
    Text(String),
    Number(f64),
    Query(QueryColumn),
    Shared(shared::SharedSum),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QueryColumn {
    query: String,
    #[allow(dead_code)]
    column: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum Trend {
    Values(Vec<f64>),
    Query(QueryColumn),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Stat {
    pub label: String,
    pub value: Figure,
    pub hint: Option<String>,
    pub format: Option<Format>,
    pub trend: Option<Trend>,
    /// The sum of shared rows that `value` was written from.
    #[serde(skip)]
    shared: Option<shared::SharedSum>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Bar {
    pub name: String,
    pub value: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Series {
    pub name: String,
    pub values: Vec<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub(crate) struct QuerySeries {
    name: String,
    column: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub(crate) struct BarFrom {
    query: String,
    name: String,
    value: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum BarSource {
    Single(BarFrom),
    Stacked(LineFrom),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub(crate) struct LineFrom {
    query: String,
    label: String,
    series: Vec<QuerySeries>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TableFrom {
    query: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub(crate) struct TimelineFrom {
    query: String,
    when: String,
    title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ColumnKind {
    Text,
    Number,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Column {
    pub id: String,
    pub title: String,
    pub kind: Option<ColumnKind>,
    pub width: Option<f64>,
    pub format: Option<Format>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum Cell {
    String(String),
    Number(f64),
    Bool(bool),
    Null(()),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum Row {
    Array(Vec<Cell>),
    Object(BTreeMap<String, Cell>),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Event {
    pub when: String,
    pub title: String,
    #[serde(default)]
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Node {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Edge {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Part {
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
        items: Option<Vec<Stat>>,
        filter: Option<bool>,
        error: Option<String>,
    },
    BarChart {
        id: String,
        label: Option<String>,
        horizontal: Option<bool>,
        bars: Option<Vec<Bar>>,
        labels: Option<Vec<String>>,
        series: Option<Vec<Series>>,
        from: Option<BarSource>,
        of: Option<String>,
        by: Option<String>,
        sum: Option<String>,
        split: Option<String>,
        filter: Option<bool>,
        format: Option<Format>,
        error: Option<String>,
    },
    DonutChart {
        id: String,
        label: Option<String>,
        slices: Option<Vec<Bar>>,
        from: Option<BarFrom>,
        of: Option<String>,
        by: Option<String>,
        sum: Option<String>,
        filter: Option<bool>,
        format: Option<Format>,
        error: Option<String>,
    },
    LineChart {
        id: String,
        label: Option<String>,
        labels: Option<Vec<String>>,
        series: Option<Vec<Series>>,
        from: Option<LineFrom>,
        of: Option<String>,
        by: Option<String>,
        sum: Option<String>,
        split: Option<String>,
        filter: Option<bool>,
        format: Option<Format>,
        error: Option<String>,
    },
    Table {
        id: String,
        columns: Vec<Column>,
        rows: Option<Vec<Row>>,
        from: Option<TableFrom>,
        of: Option<String>,
        by: Option<String>,
        filter: Option<bool>,
        search: Option<bool>,
        filters: Option<Vec<String>>,
        sort: Option<bool>,
        group: Option<String>,
        totals: Option<Vec<String>>,
        error: Option<String>,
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
        error: Option<String>,
    },
    Graph {
        id: String,
        nodes: Vec<Node>,
        edges: Vec<Edge>,
    },
}

/// The page in `input`, or the first reason it is refused, led by its place.
pub(crate) fn check(input: &[u8]) -> Result<Page, String> {
    if input.len() > 512 * 1024 {
        return Err("$: file exceeds 512 KiB".into());
    }
    let value: serde_json::Value =
        serde_json::from_slice(input).map_err(|e| format!("$: invalid JSON: {e}"))?;
    strings(&value, "$")?;
    let mut page: Page =
        serde_json::from_value(value).map_err(|e| format!("$: invalid page: {e}"))?;
    if page.v != 1 {
        return Err("v: version must be 1".into());
    }
    if page.queries.len() > 10 {
        return Err("queries: at most 10 queries".into());
    }
    if let Some(name) = page
        .queries
        .iter()
        .find(|(_, q)| !one_select(q))
        .map(|q| q.0)
    {
        return Err(format!("queries.{name}: query must be one SELECT"));
    }
    if page.filled_at.is_none() && !page.errors.is_empty() {
        return Err("errors: only a filled page has errors".into());
    }
    shared::check_data(&page)?;
    let mut checker = Checker {
        page: &page,
        count: 0,
    };
    checker.parts(&page.parts, "parts", 1)?;
    let filled = page.filled_at.is_some();
    shared::draw(&mut page.parts, &page.data, filled, "parts")?;
    Ok(page)
}

fn strings(v: &serde_json::Value, path: &str) -> Result<(), String> {
    let long = || format!("{path}: string exceeds 16 KiB");
    match v {
        serde_json::Value::String(s) if s.len() > 16384 => Err(long()),
        serde_json::Value::Array(a) => a
            .iter()
            .enumerate()
            .try_for_each(|(i, v)| strings(v, &format!("{path}[{i}]"))),
        serde_json::Value::Object(m) => m.iter().try_for_each(|(k, v)| {
            if k.len() > 16384 {
                return Err(long());
            }
            strings(v, &format!("{path}.{k}"))
        }),
        _ => Ok(()),
    }
}

/// Whether `query` is one SELECT, as `yard page check` decides it (`yard/src/pages/mod.rs`): a
/// `;` inside quotes or a comment ends no statement.
fn one_select(query: &str) -> bool {
    let q = query.trim();
    if !starts_a_select(q) {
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

/// Whether `sql`, past its leading comments, starts with SELECT or WITH.
fn starts_a_select(sql: &str) -> bool {
    let mut rest = sql.trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("--") {
            rest = after
                .split_once('\n')
                .map_or("", |(_, tail)| tail)
                .trim_start();
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after
                .split_once("*/")
                .map_or("", |(_, tail)| tail)
                .trim_start();
        } else {
            break;
        }
    }
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    word.eq_ignore_ascii_case("select") || word.eq_ignore_ascii_case("with")
}

fn size(n: usize, min: usize, max: usize, path: &str) -> Result<(), String> {
    if n < min || n > max {
        return Err(format!("{path}: must contain {min} to {max} items"));
    }
    Ok(())
}

/// An id: 1 to 64 of `a-z`, `0-9`, `_` and `-`, new to `seen`.
fn id<'a>(name: &'a str, path: &str, seen: &mut HashSet<&'a str>) -> Result<(), String> {
    let valid = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if !valid {
        return Err(format!("{path}: invalid id"));
    }
    if !seen.insert(name) {
        return Err(format!("{path}: duplicate id"));
    }
    Ok(())
}

struct Checker<'p> {
    page: &'p Page,
    count: usize,
}

impl Checker<'_> {
    fn query(&self, name: &str, path: &str) -> Result<(), String> {
        if !self.page.queries.contains_key(name) {
            return Err(format!("{path}: unknown query"));
        }
        Ok(())
    }

    /// A part's figures come from exactly one of the page and a query; a part that filling
    /// could not feed has an `error` and neither.
    fn source(&self, written: bool, from: bool, error: bool, path: &str) -> Result<(), String> {
        if error {
            if written || from || self.page.filled_at.is_none() {
                return Err(format!("{path}: an error replaces a filled part's figures"));
            }
        } else if written == from {
            return Err(format!("{path}: provide figures or from, not both"));
        } else if from && self.page.filled_at.is_some() {
            return Err(format!("{path}: a filled page has figures, not from"));
        }
        Ok(())
    }

    fn parts(&mut self, parts: &[Part], path: &str, depth: usize) -> Result<(), String> {
        if depth > 8 && !parts.is_empty() {
            return Err(format!("{path}: parts exceed 8 levels"));
        }
        self.count += parts.len();
        if self.count > 256 {
            return Err("parts: at most 256 parts".into());
        }
        // A query may match nothing, so a filled page's figures may be empty.
        let least = usize::from(self.page.filled_at.is_none());
        let mut ids = HashSet::new();
        for (i, part) in parts.iter().enumerate() {
            let p = format!("{path}[{i}]");
            if let Part::Fold { id: name, .. }
            | Part::BarChart { id: name, .. }
            | Part::DonutChart { id: name, .. }
            | Part::LineChart { id: name, .. }
            | Part::Table { id: name, .. }
            | Part::Diff { id: name, .. }
            | Part::Graph { id: name, .. } = part
            {
                id(name, &format!("{p}.id"), &mut ids)?;
            }
            // One that reads shared rows is refused there for having its own figures.
            let shares = shared::check_part(part, &p, self.page)?;
            match part {
                Part::Fold { parts, .. } => {
                    self.parts(parts, &format!("{p}.parts"), depth + 1)?;
                }
                Part::Stats { items, error, .. } => match (items, error) {
                    (None, Some(_)) if self.page.filled_at.is_some() => (),
                    (Some(items), error) if error.is_none() || shares => {
                        size(items.len(), 1, 8, &format!("{p}.items"))?;
                        let (mut queried, mut written) = (false, false);
                        for (j, item) in items.iter().enumerate() {
                            let path = format!("{p}.items[{j}].trend");
                            match &item.trend {
                                Some(Trend::Values(values)) => size(values.len(), 0, 64, &path)?,
                                Some(Trend::Query(q)) => {
                                    if self.page.filled_at.is_some() {
                                        return Err(format!(
                                            "{path}: a filled page has figures, not a query"
                                        ));
                                    }
                                    self.query(&q.query, &format!("{path}.query"))?;
                                }
                                None => (),
                            }
                            written |= matches!(item.value, Figure::Text(_) | Figure::Number(_));
                            if let Figure::Query(q) = &item.value {
                                queried = true;
                                if self.page.filled_at.is_some() {
                                    return Err(format!(
                                        "{p}.items[{j}].value: a filled page has figures, not a query"
                                    ));
                                }
                                self.query(&q.query, &format!("{p}.items[{j}].value.query"))?;
                            }
                        }
                        if queried && written {
                            return Err(format!("{p}: provide figures or queries, not both"));
                        }
                    }
                    _ => return Err(format!("{p}: provide items, or a filled part's error")),
                },
                Part::BarChart {
                    bars,
                    labels,
                    series,
                    from,
                    error,
                    ..
                } => {
                    let stacked = labels.is_some() || series.is_some();
                    let written = bars.is_some() || stacked || shares;
                    self.source(written, from.is_some(), error.is_some() && !shares, &p)?;
                    if bars.is_some() && stacked {
                        return Err(format!("{p}: provide bars or labels and series, not both"));
                    }
                    if let Some(bars) = bars {
                        size(bars.len(), least, 64, &format!("{p}.bars"))?;
                    }
                    if stacked && (labels.is_none() || series.is_none()) {
                        return Err(format!("{p}: labels and series are required together"));
                    }
                    if let Some(labels) = labels {
                        size(labels.len(), 0, 64, &format!("{p}.labels"))?;
                    }
                    if let Some(series) = series {
                        size(series.len(), 1, 8, &format!("{p}.series"))?;
                        for (j, s) in series.iter().enumerate() {
                            let at = format!("{p}.series[{j}].values");
                            size(s.values.len(), 0, 64, &at)?;
                            if labels.as_ref().is_some_and(|l| l.len() != s.values.len()) {
                                return Err(format!("{at}: values must match labels"));
                            }
                            if s.values.iter().any(|v| *v < 0.0) {
                                return Err(format!("{at}: stacked values must be nonnegative"));
                            }
                        }
                    }
                    if let Some(f) = from {
                        match f {
                            BarSource::Single(f) => {
                                self.query(&f.query, &format!("{p}.from.query"))?
                            }
                            BarSource::Stacked(f) => {
                                self.query(&f.query, &format!("{p}.from.query"))?;
                                size(f.series.len(), 1, 8, &format!("{p}.from.series"))?;
                            }
                        }
                    }
                }
                Part::DonutChart {
                    slices,
                    from,
                    error,
                    ..
                } => {
                    self.source(
                        slices.is_some() || shares,
                        from.is_some(),
                        error.is_some() && !shares,
                        &p,
                    )?;
                    if let Some(slices) = slices {
                        size(slices.len(), 0, 8, &format!("{p}.slices"))?;
                        for (j, slice) in slices.iter().enumerate() {
                            if !slice.value.is_finite() || slice.value < 0.0 {
                                return Err(format!(
                                    "{p}.slices[{j}].value: value must be finite and nonnegative"
                                ));
                            }
                        }
                    }
                    if let Some(f) = from {
                        self.query(&f.query, &format!("{p}.from.query"))?;
                    }
                }
                Part::LineChart {
                    labels,
                    series,
                    from,
                    error,
                    ..
                } => {
                    let written = labels.is_some() || series.is_some();
                    self.source(
                        written || shares,
                        from.is_some(),
                        error.is_some() && !shares,
                        &p,
                    )?;
                    if written && (labels.is_none() || series.is_none()) {
                        return Err(format!("{p}: labels and series are required together"));
                    }
                    let labels = labels.as_deref().unwrap_or_default();
                    size(labels.len(), 0, 64, &format!("{p}.labels"))?;
                    if let Some(series) = series {
                        size(series.len(), 1, 8, &format!("{p}.series"))?;
                        for (j, s) in series.iter().enumerate() {
                            let at = format!("{p}.series[{j}].values");
                            size(s.values.len(), 0, 64, &at)?;
                            if !labels.is_empty() && labels.len() != s.values.len() {
                                return Err(format!("{at}: values must match labels"));
                            }
                        }
                    }
                    if let Some(f) = from {
                        self.query(&f.query, &format!("{p}.from.query"))?;
                        size(f.series.len(), 1, 8, &format!("{p}.from.series"))?;
                    }
                }
                Part::Table {
                    columns,
                    rows,
                    from,
                    filters,
                    group,
                    totals,
                    error,
                    ..
                } => {
                    self.source(
                        rows.is_some() || shares,
                        from.is_some(),
                        error.is_some() && !shares,
                        &p,
                    )?;
                    size(columns.len(), 1, 16, &format!("{p}.columns"))?;
                    let mut names = HashSet::new();
                    for (j, c) in columns.iter().enumerate() {
                        id(&c.id, &format!("{p}.columns[{j}].id"), &mut names)?;
                    }
                    if let Some(rows) = rows {
                        size(rows.len(), 0, 2000, &format!("{p}.rows"))?;
                        for (j, row) in rows.iter().enumerate() {
                            match row {
                                Row::Array(a) if a.len() != columns.len() => {
                                    return Err(format!("{p}.rows[{j}]: row must match columns"));
                                }
                                Row::Object(m) if m.keys().any(|k| !names.contains(k.as_str())) => {
                                    return Err(format!("{p}.rows[{j}]: unknown column"));
                                }
                                _ => (),
                            }
                        }
                    }
                    if let Some(f) = from {
                        self.query(&f.query, &format!("{p}.from.query"))?;
                    }
                    let known = filters.iter().chain(totals).flatten().chain(group);
                    for name in known {
                        if !names.contains(name.as_str()) {
                            return Err(format!("{p}: unknown column"));
                        }
                    }
                    for name in totals.iter().flatten() {
                        if !columns
                            .iter()
                            .any(|c| c.id == *name && c.kind == Some(ColumnKind::Number))
                        {
                            return Err(format!("{p}.totals: total requires a number column"));
                        }
                    }
                }
                Part::Timeline { items, from, error } => {
                    self.source(items.is_some(), from.is_some(), error.is_some(), &p)?;
                    if let Some(items) = items {
                        size(items.len(), least, 40, &format!("{p}.items"))?;
                        for (j, e) in items.iter().enumerate() {
                            self.parts(&e.parts, &format!("{p}.items[{j}].parts"), depth + 1)?;
                        }
                    }
                    if let Some(f) = from {
                        self.query(&f.query, &format!("{p}.from.query"))?;
                    }
                }
                Part::Graph { nodes, edges, .. } => {
                    size(nodes.len(), 1, 12, &format!("{p}.nodes"))?;
                    size(edges.len(), 0, 18, &format!("{p}.edges"))?;
                    let mut names = HashSet::new();
                    for (j, n) in nodes.iter().enumerate() {
                        id(&n.id, &format!("{p}.nodes[{j}].id"), &mut names)?;
                    }
                    for (j, e) in edges.iter().enumerate() {
                        for (key, end) in [("from", &e.from), ("to", &e.to)] {
                            if !names.contains(end.as_str()) {
                                return Err(format!("{p}.edges[{j}].{key}: unknown node"));
                            }
                        }
                    }
                }
                _ => (),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page a role may publish must not be refused here, or its owner never sees it.
    #[test]
    fn a_query_yardd_accepts_is_accepted_and_a_second_statement_is_not() {
        for query in [
            "SELECT ';' AS a;",
            "WITH x AS (SELECT 1 AS a) SELECT a FROM x",
            "-- first; second\n/* a; b */ with x AS (SELECT 1 AS a) SELECT a FROM x",
        ] {
            assert!(one_select(query), "{query}");
        }
        for query in [
            "WITH x AS (SELECT 1) SELECT 1; SELECT 2",
            "WITHOUT x",
            "DELETE FROM x",
        ] {
            assert!(!one_select(query), "{query}");
        }
    }
}
