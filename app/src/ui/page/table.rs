//! A page's table: Rune's `Table` header over rows this file lays out, so a group's name can
//! span its row. Only the rows in view are drawn, and a wide table scrolls sideways in its box.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use rune::{Align, El, GrowthSpec, ScrollSpec, TextEdit, col, row};
use rune_kit::{
    Button, ButtonVariant, Collapsible, SortDir, Table, TableColumn, TableState, TextInput,
};

use super::{Draw, figure, weak, wrapped};
use crate::client::page::{Cell, Column, ColumnKind, Part, Row};
use crate::profile::Zone;

/// A column's width, in points, when the page gives none.
const TEXT_WIDTH: f32 = 160.0;
const NUMBER_WIDTH: f32 = 96.0;
/// The tallest a table's box gets before its rows scroll.
const HEIGHT: f32 = 420.0;

/// What the reader has done to one table.
pub(super) struct TableUi {
    state: TableState,
    search: TextEdit,
    /// The value each filtered column is held to, by column id.
    chosen: BTreeMap<String, String>,
    /// The column whose choices are showing.
    open: Option<String>,
}

impl Default for TableUi {
    fn default() -> Self {
        TableUi {
            state: TableState::new(),
            search: TextEdit::new(String::new()),
            chosen: BTreeMap::new(),
            open: None,
        }
    }
}

/// One row as drawn.
enum Line {
    Group(String),
    /// The page's row at this index, as each column shows it.
    Row(usize, Vec<String>),
    Totals(Vec<String>),
}

impl Line {
    fn key(&self, at: &str) -> String {
        match self {
            Line::Group(name) => format!("{at}.group.{name}"),
            Line::Row(i, _) => format!("{at}.row.{i}"),
            Line::Totals(_) => format!("{at}.totals"),
        }
    }
}

fn base_width(c: &Column) -> f32 {
    let default = match c.kind {
        Some(ColumnKind::Number) => NUMBER_WIDTH,
        _ => TEXT_WIDTH,
    };
    c.width.map_or(default, |w| (w as f32).clamp(48.0, 800.0))
}

fn cell<'a>(row: &'a Row, columns: &[Column], i: usize) -> Option<&'a Cell> {
    match row {
        Row::Array(cells) => cells.get(i),
        Row::Object(cells) => cells.get(&columns[i].id),
    }
}

fn shown(cell: Option<&Cell>, column: &Column, zone: Zone) -> String {
    match cell {
        Some(Cell::String(s)) => s.clone(),
        Some(Cell::Number(n)) => figure(*n, column.format, zone),
        Some(Cell::Bool(b)) => b.to_string(),
        Some(Cell::Null(())) | None => String::new(),
    }
}

/// Numbers by size, then text without case (true and false as written), then the empty cells.
fn compare(a: Option<&Cell>, b: Option<&Cell>) -> Ordering {
    let rank = |c: Option<&Cell>| match c {
        Some(Cell::Number(_)) => 0,
        Some(Cell::Bool(_) | Cell::String(_)) => 1,
        _ => 2,
    };
    match (a, b) {
        (Some(Cell::Number(a)), Some(Cell::Number(b))) => a.total_cmp(b),
        (Some(Cell::String(a)), Some(Cell::String(b))) => a.to_lowercase().cmp(&b.to_lowercase()),
        (Some(Cell::String(a)), Some(Cell::Bool(b))) => a.to_lowercase().cmp(&b.to_string()),
        (Some(Cell::Bool(a)), Some(Cell::String(b))) => a.to_string().cmp(&b.to_lowercase()),
        (Some(Cell::Bool(a)), Some(Cell::Bool(b))) => a.cmp(b),
        _ => rank(a).cmp(&rank(b)),
    }
}

/// The rows that pass the search and the filters, sorted, under their groups' names, with
/// the sums of the columns in `totals` last.
fn lines(
    columns: &[Column],
    rows: &[Row],
    ui: &TableUi,
    group: Option<usize>,
    totals: &[String],
    zone: Zone,
) -> Vec<Line> {
    let needle = ui.search.text.trim().to_lowercase();
    let mut kept: Vec<(usize, Vec<String>)> = rows
        .iter()
        .enumerate()
        .map(|(r, row)| {
            let texts = columns
                .iter()
                .enumerate()
                .map(|(i, c)| shown(cell(row, columns, i), c, zone))
                .collect::<Vec<_>>();
            (r, texts)
        })
        .filter(|(_, texts)| {
            needle.is_empty() || texts.iter().any(|t| t.to_lowercase().contains(&needle))
        })
        .filter(|(_, texts)| {
            columns
                .iter()
                .zip(texts)
                .all(|(c, t)| ui.chosen.get(&c.id).is_none_or(|v| v == t))
        })
        .collect();
    if let Some((id, dir)) = ui.state.sort()
        && let Some(i) = columns.iter().position(|c| c.id == id)
    {
        kept.sort_by(|(a, _), (b, _)| {
            let a = cell(&rows[*a], columns, i);
            let b = cell(&rows[*b], columns, i);
            let empty = |c: Option<&Cell>| matches!(c, None | Some(Cell::Null(())));
            // Empty cells stay last either way.
            match (dir, empty(a) || empty(b)) {
                (SortDir::Descending, false) => compare(b, a),
                _ => compare(a, b),
            }
        });
    }
    let sums = (!totals.is_empty()).then(|| {
        let mut sums: Vec<String> = columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                if !totals.contains(&c.id) {
                    return String::new();
                }
                let sum = kept
                    .iter()
                    .filter_map(|(r, _)| match cell(&rows[*r], columns, i) {
                        Some(Cell::Number(n)) => Some(*n),
                        _ => None,
                    })
                    .fold(0.0, |a, b| a + b);
                figure(sum, c.format, zone)
            })
            .collect();
        if sums[0].is_empty() {
            sums[0] = "Total".into();
        }
        sums
    });
    let mut out = Vec::with_capacity(kept.len());
    match group {
        Some(g) => {
            // Groups come in the order their first row does.
            let mut names: Vec<String> = Vec::new();
            let mut of: BTreeMap<String, Vec<(usize, Vec<String>)>> = BTreeMap::new();
            for (r, texts) in kept {
                let name = texts[g].clone();
                if !of.contains_key(&name) {
                    names.push(name.clone());
                }
                of.entry(name).or_default().push((r, texts));
            }
            for name in names {
                let members = of.remove(&name).unwrap_or_default();
                out.push(Line::Group(name));
                out.extend(members.into_iter().map(|(r, t)| Line::Row(r, t)));
            }
        }
        None => out.extend(kept.into_iter().map(|(r, t)| Line::Row(r, t))),
    }
    out.extend(sums.map(Line::Totals));
    out
}

impl<S: 'static, F, G> Draw<'_, S, F, G>
where
    F: for<'a> Fn(&'a S) -> &'a super::PageView + Copy + 'static,
    G: for<'a> Fn(&'a mut S) -> &'a mut super::PageView + Copy + 'static,
{
    pub(super) fn table(&self, part: &Part, at: &str) -> El {
        let Part::Table {
            columns,
            rows: Some(rows),
            search,
            filters,
            sort,
            group,
            totals,
            ..
        } = part
        else {
            unreachable!("only a filled table is drawn");
        };
        let k = self.k;
        let (get, get_mut) = (self.get, self.get_mut);
        let ui = &get(self.s).tables[at];
        let mut all = col().w_full().min_w(0.0).gap(8.0);

        if *search == Some(true) {
            let place = at.to_owned();
            all = all.child(
                TextInput::new(&ui.search)
                    .selection_color(crate::ui::theme::selection(k))
                    .placeholder("Search")
                    .label("Search the table")
                    .width(None)
                    .on_edit_opt(move |s: &mut S| {
                        get_mut(s).tables.get_mut(&place).map(|t| &mut t.search)
                    })
                    .build(k)
                    .key(format!("{at}.search")),
            );
        }
        for id in filters.iter().flatten() {
            if let Some(i) = columns.iter().position(|c| c.id == *id) {
                all = all.child(self.filter(columns, rows, i, at, ui));
            }
        }

        let group = group
            .as_ref()
            .and_then(|g| columns.iter().position(|c| c.id == *g));
        let totals = totals.as_deref().unwrap_or_default();
        let lines: Rc<[Line]> = lines(columns, rows, ui, group, totals, self.zone).into();

        let header: Vec<TableColumn> = columns
            .iter()
            .map(|c| {
                let number = c.kind == Some(ColumnKind::Number);
                let base = base_width(c);
                let mut column = TableColumn::new(c.id.clone(), c.title.clone())
                    .flex(base)
                    .min(base)
                    .resizable(false);
                if number {
                    column = column.align(Align::End);
                }
                if *sort == Some(true) {
                    column = column.sortable();
                }
                column
            })
            .collect();
        let width: f32 = columns.iter().map(base_width).sum();
        let (read, write) = (at.to_owned(), at.to_owned());
        let mut table = Table::new(
            move |s: &S| &get(s).tables[&read].state,
            move |s: &mut S| {
                &mut get_mut(s)
                    .tables
                    .get_mut(&write)
                    .expect("every table has its state")
                    .state
            },
            |_| 0,
            |_, _| Cow::Borrowed(""),
        );
        for column in &header {
            table = table.column(column.clone());
        }
        let head = table
            .header(self.s, k)
            .w_full()
            .fill(k.c.bg_base)
            .sticky_top(0.0);

        let header: Rc<[TableColumn]> = header.into();
        let numbers: Vec<bool> = columns
            .iter()
            .map(|c| c.kind == Some(ColumnKind::Number))
            .collect();
        let (keys, drawn) = (Rc::clone(&lines), Rc::clone(&lines));
        let (keys_at, kit) = (at.to_owned(), k.clone());
        let body = col()
            .w_full()
            .key(format!("{at}.body"))
            .growth(GrowthSpec::default())
            .virtual_rows_key_with(
                lines.len(),
                32.0,
                move |_: &S, i, emit: &mut dyn FnMut(&str)| emit(&keys[i].key(&keys_at)),
                move |_: &S, i| {
                    let k = &kit;
                    let line = &drawn[i];
                    let (texts, strong) = match line {
                        Line::Group(name) => {
                            let name = if name.is_empty() { "None" } else { name };
                            return col().w_full().padding(8.0).fill(k.c.layer_01).child(
                                wrapped(name.to_owned())
                                    .font(k.ty.ui_medium)
                                    .color(k.c.text_base),
                            );
                        }
                        Line::Row(_, texts) => (texts, false),
                        Line::Totals(texts) => (texts, true),
                    };
                    let mut all = row().w_full();
                    for ((c, number), t) in header.iter().zip(&numbers).zip(texts) {
                        let font = if strong { k.ty.ui_medium } else { k.ty.ui };
                        let text = wrapped(t.clone()).font(font).color(k.c.text_base);
                        let mut cell = col().padding(8.0).child(text);
                        if *number {
                            cell = cell.items_end();
                        }
                        all = all.child(c.size_el(cell, None));
                    }
                    all
                },
            );
        let scroll = col()
            .w_full()
            .max_h(HEIGHT)
            .scroll(ScrollSpec::default())
            .scroll_xy()
            .key(format!("{at}.scroll"))
            .child(col().w_full().min_w(width).child(head).child(body));
        all = all.child(scroll);
        if !lines.iter().any(|l| matches!(l, Line::Row(..))) {
            all = all.child(weak("No rows", k));
        }
        all
    }

    /// One filtered column: a fold naming what it is held to, over every value it can be.
    fn filter(&self, columns: &[Column], rows: &[Row], i: usize, at: &str, ui: &TableUi) -> El {
        let k = self.k;
        let get_mut = self.get_mut;
        let column = &columns[i];
        let id = column.id.clone();
        let chosen = ui.chosen.get(&id);
        let title = format!("{}: {}", column.title, chosen.map_or("All", String::as_str));
        let open = ui.open.as_ref() == Some(&id);
        let (place, pressed) = (at.to_owned(), id.clone());
        let mut fold = Collapsible::new(title, open)
            .key(format!("{at}.filter.{id}"))
            .wrap()
            .on_toggle(move |s: &mut S| {
                if let Some(t) = get_mut(s).tables.get_mut(&place) {
                    t.open = (!open).then(|| pressed.clone());
                }
            });
        if open {
            let values: BTreeSet<String> = rows
                .iter()
                .map(|r| shown(cell(r, columns, i), column, self.zone))
                .collect();
            let choices: Rc<[Option<String>]> = std::iter::once(None)
                .chain(values.into_iter().map(Some))
                .collect();
            let (keys, drawn) = (Rc::clone(&choices), Rc::clone(&choices));
            let (place, kit, of) = (at.to_owned(), k.clone(), id.clone());
            let prefix = format!("{at}.choice.{id}");
            let key_prefix = prefix.clone();
            let list = col()
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows_key_with(
                    choices.len(),
                    32.0,
                    move |_: &S, i, emit: &mut dyn FnMut(&str)| {
                        emit(&choice_key(&key_prefix, keys[i].as_deref()));
                    },
                    move |_: &S, i| {
                        let value = drawn[i].clone();
                        let label = match value.as_deref() {
                            None => "All",
                            Some("") => "None",
                            Some(v) => v,
                        };
                        let (place, of) = (place.clone(), of.clone());
                        let key = choice_key(&prefix, value.as_deref());
                        let button = Button::new(label.to_owned())
                            .variant(ButtonVariant::Ghost)
                            .on_press(move |s: &mut S| {
                                if let Some(t) = get_mut(s).tables.get_mut(&place) {
                                    match &value {
                                        Some(v) => t.chosen.insert(of.clone(), v.clone()),
                                        None => t.chosen.remove(&of),
                                    };
                                    t.open = None;
                                }
                            })
                            .build(&kit)
                            .key(key);
                        col().w_full().child(button)
                    },
                );
            fold = fold.child(
                col()
                    .w_full()
                    .max_h(200.0)
                    .scroll(ScrollSpec::default())
                    .key(format!("{at}.choices.{id}"))
                    .child(list),
            );
        }
        fold.build(k)
    }
}

fn choice_key(prefix: &str, value: Option<&str>) -> String {
    match value {
        None => prefix.to_owned(),
        Some(v) => format!("{prefix}={v}"),
    }
}
