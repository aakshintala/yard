//! Rows that several parts of a page share through `of`, and the groups and sums each part makes
//! of them (`yard/docs/design/pages.md`, "Shared rows"). The app shares no crate with `yardd`, so
//! the rules and limits of its `src/pages/shared.rs` are repeated here.
//!
//! Holds: the `data` rows, the check of parts that read them, and the grouping that writes each
//! part's figures into it. Edit it for how a part groups shared rows, together with `yardd`'s.
//! The app alone also holds a column to one value ([`Hold`]) and groups only the matching rows.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Deserialize;

use super::{Bar, Cell, Column, ColumnKind, Figure, Page, Part, Row, Series, size};

/// The most rows one `data` entry holds.
const ROWS: usize = 2000;
/// The most columns they have.
const COLUMNS: usize = 16;
const POINTS: usize = 64;
const SERIES: usize = 8;
const SLICES: usize = 8;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SharedRows {
    columns: Vec<String>,
    rows: Vec<Vec<Cell>>,
}

/// A stat's value: the sum of one column of shared rows.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SharedSum {
    of: String,
    sum: String,
}

/// A column of shared rows held to one value, for every part that reads the same rows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Hold {
    pub of: String,
    pub column: String,
    pub value: String,
}

pub(super) type Data = BTreeMap<String, SharedRows>;

/// Check the page's `data`, whose rows a part may read by column name.
pub(super) fn check_data(page: &Page) -> Result<(), String> {
    for (name, data) in &page.data {
        let path = format!("data.{name}");
        if page.queries.contains_key(name) {
            return Err(format!("{path}: name is also a query"));
        }
        if data.columns.is_empty() || data.columns.len() > COLUMNS {
            return Err(format!(
                "{path}.columns: shared rows must have 1 to {COLUMNS} columns"
            ));
        }
        let mut seen = HashSet::new();
        if let Some(twice) = data.columns.iter().find(|column| !seen.insert(*column)) {
            return Err(format!("{path}.columns: duplicate column {twice}"));
        }
        size(data.rows.len(), 0, ROWS, &format!("{path}.rows"))?;
        if let Some(n) = data.rows.iter().position(|r| r.len() != data.columns.len()) {
            return Err(format!("{path}.rows[{n}]: row must match columns"));
        }
    }
    Ok(())
}

/// The shared rows `part` itself reads; not those of parts inside it.
fn reads(part: &Part) -> Vec<&str> {
    match part {
        Part::BarChart { of, .. }
        | Part::DonutChart { of, .. }
        | Part::LineChart { of, .. }
        | Part::Table { of, .. } => of.iter().map(String::as_str).collect(),
        Part::Stats {
            items: Some(items), ..
        } => items
            .iter()
            .filter_map(|item| match (&item.value, &item.shared) {
                (Figure::Shared(sum), _) | (_, Some(sum)) => Some(sum.of.as_str()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether holds on its rows change `part`: it reads some, draws them and does not opt out.
pub(crate) fn filters(part: &Part) -> bool {
    match part {
        Part::BarChart { filter, error, .. }
        | Part::LineChart { filter, error, .. }
        | Part::DonutChart { filter, error, .. }
        | Part::Table { filter, error, .. }
        | Part::Stats { filter, error, .. } => {
            filter.is_none() && error.is_none() && !reads(part).is_empty()
        }
        _ => false,
    }
}

/// Whether `hold` leaves rows out of `part`. One that groups by the held column keeps them all.
pub(crate) fn narrows(part: &Part, hold: &Hold) -> bool {
    let (by, split) = match part {
        Part::BarChart { by, split, .. } | Part::LineChart { by, split, .. } => (by, split),
        Part::DonutChart { by, .. } | Part::Table { by, .. } => (by, &None),
        _ => (&None, &None),
    };
    let own = [by, split].into_iter().flatten().any(|c| *c == hold.column);
    !own && filters(part) && reads(part).contains(&hold.of.as_str())
}

impl Page {
    /// Whether the held value is still in its rows.
    pub(crate) fn has(&self, hold: &Hold) -> bool {
        let cells = self.data.get(&hold.of);
        let mut cells = cells.and_then(|rows| rows.column(&hold.column).ok());
        cells.as_mut().is_some_and(|cells| {
            cells.any(|cell| matches!(cell, Cell::String(value) if *value == hold.value))
        })
    }

    /// `part` with the figures of the rows that match `holds`, or None when they change nothing.
    /// Figures that cannot be drawn become its error.
    pub(crate) fn held(&self, part: &Part, holds: &[Hold]) -> Option<Part> {
        let holds: Vec<&Hold> = holds.iter().filter(|hold| narrows(part, hold)).collect();
        if holds.is_empty() {
            return None;
        }
        let mut part = part.clone();
        if let Err(reason) = group(&mut part, &self.data, &holds) {
            fail(&mut part, reason);
        }
        Some(part)
    }
}

fn fail(part: &mut Part, reason: String) {
    if let Part::BarChart { error, .. }
    | Part::LineChart { error, .. }
    | Part::DonutChart { error, .. }
    | Part::Table { error, .. }
    | Part::Stats { error, .. } = part
    {
        // The reason filling gave, as of a failed query, says more.
        error.get_or_insert(reason);
    }
}

/// Check how `part` names shared rows; `draw` groups them. Returns whether it reads any.
pub(super) fn check_part(part: &Part, path: &str, page: &Page) -> Result<bool, String> {
    let reads = reads(part);
    let shares = !reads.is_empty();
    let (own, filter, error) = match part {
        Part::BarChart {
            bars,
            labels,
            series,
            from,
            by,
            sum,
            split,
            filter,
            error,
            ..
        } => {
            keys(shares, &[by, sum], &[split], path)?;
            let own = bars.is_some() || labels.is_some() || series.is_some();
            (own || from.is_some(), filter, error)
        }
        Part::LineChart {
            labels,
            series,
            from,
            by,
            sum,
            split,
            filter,
            error,
            ..
        } => {
            keys(shares, &[by, sum], &[split], path)?;
            let own = labels.is_some() || series.is_some();
            (own || from.is_some(), filter, error)
        }
        Part::DonutChart {
            slices,
            from,
            by,
            sum,
            filter,
            error,
            ..
        } => {
            keys(shares, &[by, sum], &[], path)?;
            (slices.is_some() || from.is_some(), filter, error)
        }
        Part::Table {
            columns,
            rows,
            from,
            by,
            filter,
            error,
            ..
        } => {
            keys(shares, &[], &[by], path)?;
            if let Some(by) = by {
                check_grouped_columns(columns, by, path)?;
            }
            (rows.is_some() || from.is_some(), filter, error)
        }
        Part::Stats {
            items,
            filter,
            error,
        } => {
            // Filling takes the items of a part whose own query failed, and with them any `of`.
            if items.is_none() && *filter == Some(false) {
                return Ok(false);
            }
            (false, filter, error)
        }
        _ => return Ok(false),
    };
    if shares && own {
        return Err(format!("{path}: provide of, or figures or from, not both"));
    }
    match filter {
        Some(_) if !shares => return Err(format!("{path}: filter needs of")),
        Some(true) => return Err(format!("{path}: filter can only be false")),
        _ => (),
    }
    if page.filled_at.is_none() {
        if shares && error.is_some() {
            return Err(format!("{path}: only a filled part has an error"));
        }
        // Filling drops a shared query, and leaves no rows when it failed.
        for name in reads {
            if !page.queries.contains_key(name) && !page.data.contains_key(name) {
                return Err(format!("{path}: of names no query or data: {name}"));
            }
        }
    }
    Ok(shares)
}

/// Refuse a missing key that `of` needs, or any given without it.
fn keys(
    shares: bool,
    needed: &[&Option<String>],
    optional: &[&Option<String>],
    path: &str,
) -> Result<(), String> {
    if shares && needed.iter().any(|key| key.is_none()) {
        return Err(format!("{path}: of needs by and sum"));
    }
    if !shares && needed.iter().chain(optional).any(|key| key.is_some()) {
        return Err(format!("{path}: by, sum and split need of"));
    }
    Ok(())
}

/// A table with `by` has that column and number columns only.
fn check_grouped_columns(columns: &[Column], by: &str, path: &str) -> Result<(), String> {
    if !columns.iter().any(|column| column.id == by) {
        return Err(format!("{path}: by must be one of the columns"));
    }
    for (n, column) in columns.iter().enumerate() {
        let number = column.kind == Some(ColumnKind::Number);
        if number == (column.id == by) {
            let reason = match number {
                true => "the by column holds text",
                false => "a column beside by must be a number column",
            };
            return Err(format!("{path}.columns[{n}]: {reason}"));
        }
    }
    Ok(())
}

/// Write the groups of every part that reads `data` into it as its own figures. On a `filled`
/// page rows that cannot be grouped are that part's error; otherwise they refuse the page.
pub(super) fn draw(
    parts: &mut [Part],
    data: &Data,
    filled: bool,
    path: &str,
) -> Result<(), String> {
    for (n, part) in parts.iter_mut().enumerate() {
        let path = format!("{path}[{n}]");
        match part {
            Part::Fold { parts, .. } => draw(parts, data, filled, &format!("{path}.parts"))?,
            Part::Timeline {
                items: Some(items), ..
            } => {
                for (m, item) in items.iter_mut().enumerate() {
                    let path = format!("{path}.items[{m}].parts");
                    draw(&mut item.parts, data, filled, &path)?;
                }
            }
            _ => (),
        }
        let missing = reads(part)
            .into_iter()
            .find(|name| !data.contains_key(*name));
        let grouped = match missing {
            Some(name) if filled => Err(format!("of names no query or data: {name}")),
            _ => group(part, data, &[]),
        };
        if let Err(reason) = grouped {
            if !filled {
                return Err(format!("{path}: {reason}"));
            }
            fail(part, reason);
        }
    }
    Ok(())
}

/// Write the groups of `part`'s rows that match `holds` into it. Rows not in `data` yet change
/// nothing.
fn group(part: &mut Part, data: &Data, holds: &[&Hold]) -> Result<(), String> {
    match part {
        Part::BarChart {
            of: Some(of),
            by: Some(by),
            sum: Some(sum),
            split,
            bars,
            labels,
            series,
            ..
        } => {
            let Some(rows) = data.get(of) else {
                return Ok(());
            };
            let chart = rows.chart(by, sum, split.as_deref(), &rows.kept(of, holds)?)?;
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
            of: Some(of),
            by: Some(by),
            sum: Some(sum),
            split,
            labels,
            series,
            ..
        } => {
            if let Some(rows) = data.get(of) {
                let chart = rows.chart(by, sum, split.as_deref(), &rows.kept(of, holds)?)?;
                (*labels, *series) = (Some(chart.0), Some(chart.1));
            }
        }
        Part::DonutChart {
            of: Some(of),
            by: Some(by),
            sum: Some(sum),
            slices,
            ..
        } => {
            let Some(rows) = data.get(of) else {
                return Ok(());
            };
            let mut groups = largest_first(rows.groups(by, &[sum], &[])?);
            if groups.len() > SLICES {
                return Err(format!("chart exceeds {SLICES} slices"));
            }
            if !holds.is_empty() {
                // A slice keeps its place, and so its colour, whatever is held.
                let kept = rows.groups(by, &[sum], &rows.kept(of, holds)?)?;
                let mut kept: HashMap<_, _> = kept.into_iter().collect();
                for (name, sums) in &mut groups {
                    *sums = kept.remove(name).unwrap_or_else(|| vec![0.0]);
                }
            }
            if groups.iter().any(|(_, sums)| sums[0] < 0.0) {
                return Err("slice value must be finite and nonnegative".into());
            }
            let bar = |(name, sums): (String, Vec<f64>)| Bar {
                name,
                value: sums[0],
            };
            *slices = Some(groups.into_iter().map(bar).collect());
        }
        Part::Table {
            of: Some(of),
            by,
            columns,
            rows: shown,
            ..
        } => {
            if let Some(rows) = data.get(of) {
                let kept = rows.kept(of, holds)?;
                *shown = Some(match by {
                    Some(by) => rows.grouped_rows(columns, by, &kept)?,
                    None => rows.listed(columns, &kept)?,
                });
            }
        }
        Part::Stats {
            items: Some(items), ..
        } => {
            for item in items {
                if let Figure::Shared(sum) = &item.value {
                    item.shared = Some(sum.clone());
                }
                if let Some(sum) = &item.shared
                    && let Some(rows) = data.get(&sum.of)
                {
                    let values = rows.numbers(&sum.sum, &rows.kept(&sum.of, holds)?)?;
                    // `sum` of no numbers is -0, which would be shown.
                    let total = values.iter().fold(0.0, |total, value| total + value);
                    item.value = Figure::Number(finite(total)?);
                }
            }
        }
        _ => (),
    }
    Ok(())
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

    /// Which rows match every hold on them, as `of` names them.
    fn kept(&self, of: &str, holds: &[&Hold]) -> Result<Vec<bool>, String> {
        let mut kept = vec![true; self.rows.len()];
        for hold in holds.iter().filter(|hold| hold.of == of) {
            for (kept, value) in kept.iter_mut().zip(self.texts(&hold.column)?) {
                *kept &= value == Some(hold.value.as_str());
            }
        }
        Ok(kept)
    }

    /// A summed column: NULL adds nothing, and neither does a row that is not `kept`. An empty
    /// `kept` keeps them all.
    fn numbers(&self, name: &str, kept: &[bool]) -> Result<Vec<f64>, String> {
        self.column(name)?
            .enumerate()
            .map(|(row, cell)| match cell {
                Cell::Number(_) if kept.get(row) == Some(&false) => Ok(0.0),
                Cell::Number(number) => Ok(*number),
                Cell::Null(()) => Ok(0.0),
                _ => Err(format!("column {name} must hold numbers")),
            })
            .collect()
    }

    /// Each value of `by`, as it first appears, with the sum of each column.
    fn groups(
        &self,
        by: &str,
        sums: &[&str],
        kept: &[bool],
    ) -> Result<Vec<(String, Vec<f64>)>, String> {
        let names = self.texts(by)?;
        let columns = sums
            .iter()
            .map(|sum| self.numbers(sum, kept))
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
    /// appear, and a pair with no row that is `kept` is 0.
    fn chart(
        &self,
        by: &str,
        sum: &str,
        split: Option<&str>,
        kept: &[bool],
    ) -> Result<(Vec<String>, Vec<Series>), String> {
        let labels = self.texts(by)?;
        let values = self.numbers(sum, kept)?;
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

    /// A table's row for each value of `by` that a `kept` row has.
    fn grouped_rows(
        &self,
        columns: &[Column],
        by: &str,
        kept: &[bool],
    ) -> Result<Vec<Row>, String> {
        let names = self.texts(by)?.into_iter().zip(kept);
        let named: HashSet<&str> = names
            .filter_map(|(name, kept)| name.filter(|_| *kept))
            .collect();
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
        let mut groups = self.groups(by, &sums, kept)?;
        groups.retain(|(name, _)| named.contains(name.as_str()));
        Ok(largest_first(groups).into_iter().map(row).collect())
    }

    /// The `kept` rows themselves, in the table's columns.
    fn listed(&self, columns: &[Column], kept: &[bool]) -> Result<Vec<Row>, String> {
        let mut rows = vec![Vec::new(); kept.iter().filter(|kept| **kept).count()];
        for column in columns {
            match column.kind {
                Some(ColumnKind::Number) => self.numbers(&column.id, kept).map(|_| ())?,
                Some(ColumnKind::Text) => self.texts(&column.id).map(|_| ())?,
                None if self.column(&column.id)?.any(|c| matches!(c, Cell::Bool(_))) => {
                    return Err(format!("column {} must hold text or numbers", column.id));
                }
                None => (),
            }
            let cells = self.column(&column.id)?.zip(kept);
            let cells = cells.filter_map(|(cell, kept)| kept.then_some(cell));
            for (row, cell) in rows.iter_mut().zip(cells) {
                row.push(cell.clone());
            }
        }
        Ok(rows.into_iter().map(Row::Array).collect())
    }
}

#[cfg(test)]
mod tests;
