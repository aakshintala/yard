//! Rows that several parts of a page share through `of`, and the groups and
//! sums each part makes of them (`docs/design/pages.md`, "Shared rows").
//!
//! Holds: The `data` rows, the check of parts that read them, the one function
//! that groups them, and the line about parts that share none.
//!
//! Edit it for: How a part groups shared rows. The check, the fill, the plain
//! form and the live pages all group here, so that they agree; the app groups
//! by the same rules.

use super::{
    Bar, Cell, Column, ColumnKind, Figure, Page, Part, Refusal, Row, Series, refusal, size,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// The most rows one shared query or `data` entry holds.
pub(super) const ROWS: usize = 2000;
/// The most columns they have.
const COLUMNS: usize = 16;
const POINTS: usize = 64;
const SERIES: usize = 8;
const SLICES: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedRows {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

/// A stat's value: the sum of one column of shared rows.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedSum {
    pub of: String,
    pub sum: String,
}

type Data = BTreeMap<String, SharedRows>;

/// Whether a shared query's columns can be read by name.
pub(super) fn check_columns(columns: &[String]) -> Result<(), String> {
    if columns.is_empty() || columns.len() > COLUMNS {
        return Err(format!("shared rows must have 1 to {COLUMNS} columns"));
    }
    let mut seen = HashSet::new();
    match columns.iter().find(|name| !seen.insert(*name)) {
        Some(name) => Err(format!("duplicate column {name}")),
        None => Ok(()),
    }
}

/// Check the rows an author wrote under `data`.
pub(super) fn check_data(page: &Page, out: &mut Vec<Refusal>) {
    for (name, data) in &page.data {
        let path = format!("data.{name}");
        if page.queries.contains_key(name) {
            out.push(refusal(&path, "name is also a query"));
        }
        if let Err(reason) = check_columns(&data.columns) {
            out.push(refusal(&format!("{path}.columns"), &reason));
        }
        size(data.rows.len(), 0, ROWS, &format!("{path}.rows"), out);
        for (n, row) in data.rows.iter().enumerate() {
            if row.len() != data.columns.len() {
                let path = format!("{path}.rows[{n}]");
                out.push(refusal(&path, "row must match columns"));
            }
        }
    }
}

/// The shared rows `part` itself reads; not those of parts inside it.
pub(super) fn reads(part: &Part) -> Vec<&str> {
    match part {
        Part::BarChart { of, .. }
        | Part::DonutChart { of, .. }
        | Part::LineChart { of, .. }
        | Part::Table { of, .. } => of.iter().map(String::as_str).collect(),
        Part::Stats { items, .. } => items
            .iter()
            .filter_map(|item| match &item.value {
                Figure::Shared(sum) => Some(sum.of.as_str()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The shared rows that `parts` and the parts inside them read.
pub(super) fn names(parts: &[Part]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for part in parts {
        found.extend(reads(part).into_iter().map(str::to_string));
        match part {
            Part::Fold { parts, .. } => found.extend(names(parts)),
            Part::Timeline {
                items: Some(items), ..
            } => found.extend(items.iter().flat_map(|item| names(&item.parts))),
            _ => (),
        }
    }
    found
}

/// The ids of the charts and tables in `parts`, and in the parts inside them,
/// that a query of their own fills.
fn own_queries<'a>(parts: &'a [Part], found: &mut Vec<&'a str>) {
    for part in parts {
        match part {
            Part::BarChart {
                id, from: Some(_), ..
            }
            | Part::DonutChart {
                id, from: Some(_), ..
            }
            | Part::LineChart {
                id, from: Some(_), ..
            }
            | Part::Table {
                id, from: Some(_), ..
            } => found.push(id),
            Part::Fold { parts, .. } => own_queries(parts, found),
            Part::Timeline {
                items: Some(items), ..
            } => items
                .iter()
                .for_each(|item| own_queries(&item.parts, found)),
            _ => (),
        }
    }
}

/// One line naming the charts and tables that will not filter each other
/// because each uses its own `from`. None when fewer than two do.
pub fn unlinked(page: &Page) -> Option<String> {
    let mut found = Vec::new();
    own_queries(&page.parts, &mut found);
    (found.len() > 1).then(|| {
        format!(
            "These will not filter each other, as each uses its own from: {}. Parts that read the same rows with of do.",
            found.join(", ")
        )
    })
}

/// Check how `part` reads shared rows, and group those already on the page.
/// Returns whether it reads any.
pub(super) fn check_part(part: &Part, path: &str, page: &Page, out: &mut Vec<Refusal>) -> bool {
    let before = out.len();
    let reads = reads(part);
    let shares = !reads.is_empty();
    for name in &reads {
        if !page.queries.contains_key(*name) && !page.data.contains_key(*name) {
            let reason = format!("of names no query or data: {name}");
            out.push(refusal(path, &reason));
        }
    }
    let (own, filter) = match part {
        Part::BarChart {
            bars,
            labels,
            series,
            from,
            by,
            sum,
            split,
            filter,
            ..
        } => {
            keys(shares, &[by, sum], &[split], path, out);
            let own = bars.is_some() || labels.is_some() || series.is_some();
            (own || from.is_some(), filter)
        }
        Part::LineChart {
            labels,
            series,
            from,
            by,
            sum,
            split,
            filter,
            ..
        } => {
            keys(shares, &[by, sum], &[split], path, out);
            let own = labels.is_some() || series.is_some();
            (own || from.is_some(), filter)
        }
        Part::DonutChart {
            slices,
            from,
            by,
            sum,
            filter,
            ..
        } => {
            keys(shares, &[by, sum], &[], path, out);
            (slices.is_some() || from.is_some(), filter)
        }
        Part::Table {
            columns,
            rows,
            from,
            by,
            filter,
            ..
        } => {
            keys(shares, &[], &[by], path, out);
            if let Some(by) = by {
                check_grouped_columns(columns, by, path, out);
            }
            (rows.is_some() || from.is_some(), filter)
        }
        Part::Stats { filter, .. } => (false, filter),
        _ => return false,
    };
    if shares && own {
        out.push(refusal(path, "provide of, or figures or from, not both"));
    }
    match filter {
        Some(_) if !shares => out.push(refusal(path, "filter needs of")),
        Some(true) => out.push(refusal(path, "filter can only be false")),
        _ => (),
    }
    if out.len() == before
        && let Err(reason) = grouped(part, &page.data)
    {
        out.push(refusal(path, &reason));
    }
    shares
}

/// Refuse a missing key that `of` needs, or any given without it.
fn keys(
    shares: bool,
    needed: &[&Option<String>],
    optional: &[&Option<String>],
    path: &str,
    out: &mut Vec<Refusal>,
) {
    if shares && needed.iter().any(|key| key.is_none()) {
        out.push(refusal(path, "of needs by and sum"));
    }
    if !shares && needed.iter().chain(optional).any(|key| key.is_some()) {
        out.push(refusal(path, "by, sum and split need of"));
    }
}

/// A table with `by` has that column and number columns only.
fn check_grouped_columns(columns: &[Column], by: &str, path: &str, out: &mut Vec<Refusal>) {
    if !columns.iter().any(|column| column.id == by) {
        out.push(refusal(path, "by must be one of the columns"));
    }
    for (n, column) in columns.iter().enumerate() {
        let number = matches!(column.kind, Some(ColumnKind::Number));
        if number == (column.id == by) {
            let reason = match number {
                true => "the by column holds text",
                false => "a column beside by must be a number column",
            };
            out.push(refusal(&format!("{path}.columns[{n}]"), reason));
        }
    }
}

/// Whether `part`, of a filled page, can be drawn from the page's `data`.
pub(crate) fn draws(part: &serde_json::Value, data: &Data) -> bool {
    // One that is no written part, as a filled one may not be, shares nothing.
    serde_json::from_value::<Part>(part.clone()).map_or(true, |part| {
        reads(&part).iter().all(|name| data.contains_key(*name)) && grouped(&part, data).is_ok()
    })
}

/// `part` with the unfiltered groups of its rows written in as its own
/// figures. None when it reads no shared rows, or only ones not in `data`
/// yet; the error is why its rows cannot be grouped.
pub(super) fn grouped(part: &Part, data: &Data) -> Result<Option<Part>, String> {
    if !reads(part).iter().any(|name| data.contains_key(*name)) {
        return Ok(None);
    }
    let mut made = part.clone();
    match &mut made {
        Part::BarChart {
            of,
            by: Some(by),
            sum: Some(sum),
            split,
            bars,
            labels,
            series,
            ..
        } => {
            let Some(rows) = of.take().and_then(|name| data.get(&name)) else {
                return Ok(None);
            };
            let chart = rows.chart(by, sum, split.as_deref())?;
            if split.is_some() {
                if chart.1.iter().any(|s| s.values.iter().any(|v| *v < 0.0)) {
                    return Err("stacked values must be nonnegative".into());
                }
                (*labels, *series) = (Some(chart.0), Some(chart.1));
            } else {
                let values = chart.1.into_iter().flat_map(|s| s.values);
                let pairs = chart.0.into_iter().zip(values);
                *bars = Some(pairs.map(|(name, value)| Bar { name, value }).collect());
            }
        }
        Part::LineChart {
            of,
            by: Some(by),
            sum: Some(sum),
            split,
            labels,
            series,
            ..
        } => {
            let Some(rows) = of.take().and_then(|name| data.get(&name)) else {
                return Ok(None);
            };
            let chart = rows.chart(by, sum, split.as_deref())?;
            (*labels, *series) = (Some(chart.0), Some(chart.1));
        }
        Part::DonutChart {
            of,
            by: Some(by),
            sum: Some(sum),
            slices,
            ..
        } => {
            let Some(rows) = of.take().and_then(|name| data.get(&name)) else {
                return Ok(None);
            };
            let groups = rows.groups(by, &[sum])?;
            if groups.len() > SLICES {
                return Err(format!("chart exceeds {SLICES} slices"));
            }
            if groups.iter().any(|(_, sums)| sums[0] < 0.0) {
                return Err("slice value must be finite and nonnegative".into());
            }
            let bar = |(name, sums): (String, Vec<f64>)| Bar {
                name,
                value: sums[0],
            };
            *slices = Some(largest_first(groups).into_iter().map(bar).collect());
        }
        Part::Table {
            of,
            by,
            columns,
            rows: shown,
            ..
        } => {
            let Some(rows) = of.take().and_then(|name| data.get(&name)) else {
                return Ok(None);
            };
            *shown = Some(match by {
                Some(by) => rows.grouped_rows(columns, by)?,
                None => rows.listed(columns)?,
            });
        }
        Part::Stats { items, .. } => {
            for item in items {
                if let Figure::Shared(sum) = &item.value
                    && let Some(rows) = data.get(&sum.of)
                {
                    let values = rows.numbers(&sum.sum)?;
                    // `sum` of no numbers is -0, which would be shown.
                    let total = values.iter().fold(0.0, |total, value| total + value);
                    item.value = Figure::Number(finite(total)?);
                }
            }
        }
        _ => return Ok(None),
    }
    Ok(Some(made))
}

/// By the first sum, the ties by name.
fn largest_first(mut groups: Vec<(String, Vec<f64>)>) -> Vec<(String, Vec<f64>)> {
    groups.sort_by(|(a, x), (b, y)| {
        let sums = y.first().partial_cmp(&x.first());
        sums.unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.cmp(b))
    });
    groups
}

fn finite(sum: f64) -> Result<f64, String> {
    match sum.is_finite() {
        true => Ok(sum),
        false => Err("a sum is not a finite number".into()),
    }
}

/// The place of `name` in `names`, added at the end when it is new.
fn place<'a>(
    name: &'a str,
    names: &mut Vec<String>,
    places: &mut HashMap<&'a str, usize>,
) -> usize {
    *places.entry(name).or_insert_with(|| {
        names.push(name.to_string());
        names.len() - 1
    })
}

impl SharedRows {
    fn column(&self, name: &str) -> Result<impl Iterator<Item = &Cell>, String> {
        let at = self.columns.iter().position(|column| column == name);
        let at = at.ok_or_else(|| format!("missing column {name}"))?;
        if self.rows.iter().any(|row| row.len() != self.columns.len()) {
            return Err("row must match columns".into());
        }
        Ok(self.rows.iter().map(move |row| &row[at]))
    }

    /// A `by` or `split` column: None where the row is left out.
    fn texts(&self, name: &str) -> Result<Vec<Option<&str>>, String> {
        self.column(name)?
            .map(|cell| match cell {
                Cell::String(text) => Ok(Some(text.as_str())),
                Cell::Null(()) => Ok(None),
                _ => Err(format!("column {name} must hold text")),
            })
            .collect()
    }

    /// A summed column: NULL adds nothing.
    fn numbers(&self, name: &str) -> Result<Vec<f64>, String> {
        self.column(name)?
            .map(|cell| match cell {
                Cell::Number(number) => Ok(*number),
                Cell::Null(()) => Ok(0.0),
                _ => Err(format!("column {name} must hold numbers")),
            })
            .collect()
    }

    /// Each value of `by`, as it first appears, with the sum of each column.
    fn groups(&self, by: &str, sums: &[&str]) -> Result<Vec<(String, Vec<f64>)>, String> {
        let names = self.texts(by)?;
        let columns = sums
            .iter()
            .map(|sum| self.numbers(sum))
            .collect::<Result<Vec<_>, _>>()?;
        let (mut found, mut places) = (Vec::new(), HashMap::new());
        let mut totals: Vec<Vec<f64>> = Vec::new();
        for (row, name) in names.into_iter().enumerate() {
            let Some(name) = name else { continue };
            let at = place(name, &mut found, &mut places);
            if at == totals.len() {
                totals.push(vec![0.0; columns.len()]);
            }
            for (total, column) in totals[at].iter_mut().zip(&columns) {
                *total += column[row];
            }
        }
        for total in totals.iter().flatten() {
            finite(*total)?;
        }
        Ok(found.into_iter().zip(totals).collect())
    }

    /// The labels and series of a chart: one series for each value of
    /// `split`, or one named for the summed column. Both come as they first
    /// appear, and a pair with no row is 0.
    fn chart(
        &self,
        by: &str,
        sum: &str,
        split: Option<&str>,
    ) -> Result<(Vec<String>, Vec<Series>), String> {
        let labels = self.texts(by)?;
        let values = self.numbers(sum)?;
        let splits = match split {
            Some(split) => self.texts(split)?,
            None => vec![Some(sum); values.len()],
        };
        let (mut names, mut places) = (Vec::new(), HashMap::new());
        let (mut kinds, mut kind_places) = (Vec::new(), HashMap::new());
        let mut cells = Vec::new();
        for ((label, kind), value) in labels.into_iter().zip(splits).zip(values) {
            if let (Some(label), Some(kind)) = (label, kind) {
                let at = place(label, &mut names, &mut places);
                let series = place(kind, &mut kinds, &mut kind_places);
                cells.push((series, at, value));
            }
        }
        if names.len() > POINTS {
            return Err(format!("chart exceeds {POINTS} points"));
        }
        if kinds.len() > SERIES {
            return Err(format!("chart exceeds {SERIES} series"));
        }
        let mut series: Vec<Series> = kinds
            .into_iter()
            .map(|name| Series {
                name,
                values: vec![0.0; names.len()],
            })
            .collect();
        for (at, label, value) in cells {
            series[at].values[label] += value;
        }
        for value in series.iter().flat_map(|s| &s.values) {
            finite(*value)?;
        }
        Ok((names, series))
    }

    /// A table's row for each value of `by`.
    fn grouped_rows(&self, columns: &[Column], by: &str) -> Result<Vec<Row>, String> {
        let sums: Vec<&str> = columns
            .iter()
            .map(|column| column.id.as_str())
            .filter(|id| *id != by)
            .collect();
        let row = |(name, sums): (String, Vec<f64>)| {
            let mut sums = sums.into_iter().map(Cell::Number);
            let cell = |column: &Column| match column.id == by {
                true => Cell::String(name.clone()),
                false => sums.next().unwrap_or(Cell::Null(())),
            };
            Row::Array(columns.iter().map(cell).collect())
        };
        Ok(largest_first(self.groups(by, &sums)?)
            .into_iter()
            .map(row)
            .collect())
    }

    /// The rows themselves, in the table's columns.
    fn listed(&self, columns: &[Column]) -> Result<Vec<Row>, String> {
        let mut rows = vec![Vec::new(); self.rows.len()];
        for column in columns {
            match column.kind {
                Some(ColumnKind::Number) => self.numbers(&column.id).map(|_| ())?,
                Some(ColumnKind::Text) => self.texts(&column.id).map(|_| ())?,
                None if self.column(&column.id)?.any(|c| matches!(c, Cell::Bool(_))) => {
                    return Err(format!("column {} must hold text or numbers", column.id));
                }
                None => (),
            }
            for (row, cell) in rows.iter_mut().zip(self.column(&column.id)?) {
                row.push(cell.clone());
            }
        }
        Ok(rows.into_iter().map(Row::Array).collect())
    }
}
