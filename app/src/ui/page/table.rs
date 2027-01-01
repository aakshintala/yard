//! A page's table: Rune's `Table` header over rows this file lays out, so a group's name can
//! span its row. Only the rows in view are drawn, and a wide table scrolls sideways in its box.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use rune::{Align, El, GrowthSpec, ScrollSpec, TextEdit, col, row};
use rune_kit::{
    Button, ButtonVariant, Collapsible, SortDir, Table, TableColumn, TableState, TableStyle,
    TextInput,
};

use super::holds::{pressable, target};
use super::{Draw, figure_with_money, weak, wrapped};
use crate::client::page::{Cell, Column, ColumnKind, Format, Part, Row};
use crate::profile::Zone;

/// The tallest a table's box gets before its rows scroll.
const HEIGHT: f32 = 430.0;

/// The height a row of `part` is taken to have until it is drawn.
pub(super) fn row_height(part: &Part) -> f32 {
    if pressable(part) {
        target().max(32.0)
    } else {
        32.0
    }
}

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

/// Measure the unfiltered figures, including the header and the sort indicator.
pub(super) fn widths(
    part: &Part,
    zone: Zone,
    k: &rune_kit::Kit,
) -> (Vec<f32>, Option<(usize, f32)>) {
    let Part::Table {
        columns,
        rows,
        sort,
        totals,
        ..
    } = part
    else {
        return (Vec::new(), None);
    };
    let rows = rows.as_deref().unwrap_or_default();
    let measure = |s: &str, font| rune::text::measure(s, &[], font, None).0;
    let mut widths = Vec::with_capacity(columns.len());
    let mut first = None;
    for (i, c) in columns.iter().enumerate() {
        // The file format still accepts width, but sizing follows the contents.
        let _ = c.width;
        let number = c.kind == Some(ColumnKind::Number);
        let font = if number {
            k.ty.ui.features("'tnum' 1")
        } else {
            k.ty.ui
        };
        let totalled = totals.as_ref().is_some_and(|ids| ids.contains(&c.id));
        let (positive, negative) = if totalled {
            rows.iter()
                .filter_map(|r| match cell(r, columns, i) {
                    Some(Cell::Number(n)) => Some(*n),
                    _ => None,
                })
                .fold((0.0_f64, 0.0_f64), |(p, n), value| {
                    if value >= 0.0 {
                        (p + value, n)
                    } else {
                        (p, n + value)
                    }
                })
        } else {
            (0.0, 0.0)
        };
        let whole = matches!(c.format, Some(Format::Money))
            && (positive.abs() >= 100.0
                || negative.abs() >= 100.0
                || rows.iter().any(
                    |r| matches!(cell(r, columns, i), Some(Cell::Number(n)) if n.abs() >= 100.0),
                ));
        let values: Vec<String> = rows
            .iter()
            .map(|r| shown(cell(r, columns, i), c, zone, whole))
            .collect();
        let mut width = measure(&c.title, k.ty.text_small_medium)
            + if *sort == Some(true) { 20.0 } else { 0.0 };
        for (row, value) in rows.iter().zip(&values) {
            width = width.max(measure(value, font));
            if totalled && matches!(c.format, Some(Format::Money)) {
                width = width.max(measure(&shown(cell(row, columns, i), c, zone, false), font));
            }
        }
        if totalled {
            let total_font = k.ty.ui_medium.features("'tnum' 1");
            for sum in [positive, negative, positive + negative] {
                width = width.max(measure(
                    &figure_with_money(sum, c.format, zone, whole),
                    total_font,
                ));
            }
        } else if i == 0 && totals.as_ref().is_some_and(|ids| !ids.is_empty()) {
            width = width.max(measure("Total", k.ty.ui_medium));
        }
        widths.push(if !number && first.is_none() {
            (width + 16.0).max(80.0)
        } else {
            width + 16.0
        });
        if !number && first.is_none() {
            let longest = values
                .iter()
                .flat_map(|s| s.split_whitespace())
                .chain(c.title.split_whitespace())
                .map(|word| measure(word, font) + 16.0)
                .fold(0.0_f32, f32::max);
            first = Some((i, longest.clamp(80.0, 160.0)));
        }
    }
    (widths, first)
}

/// Narrow the first text column before allowing horizontal scrolling.
pub(super) fn fit_widths(part: &Part, available: f32, zone: Zone, k: &rune_kit::Kit) -> Vec<f32> {
    let (mut widths, first) = widths(part, zone, k);
    let excess = (widths.iter().sum::<f32>() - available).max(0.0);
    if let Some((i, min)) = first {
        widths[i] = (widths[i] - excess).max(min.min(widths[i]));
    }
    widths
}

fn cell<'a>(row: &'a Row, columns: &[Column], i: usize) -> Option<&'a Cell> {
    match row {
        Row::Array(cells) => cells.get(i),
        Row::Object(cells) => cells.get(&columns[i].id),
    }
}

fn shown(cell: Option<&Cell>, column: &Column, zone: Zone, whole: bool) -> String {
    match cell {
        Some(Cell::String(s)) => s.clone(),
        Some(Cell::Number(n)) => figure_with_money(*n, column.format, zone, whole),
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
    whole: &[bool],
) -> Vec<Line> {
    let needle = ui.search.text.trim().to_lowercase();
    let mut kept: Vec<(usize, Vec<String>)> = rows
        .iter()
        .enumerate()
        .map(|(r, row)| {
            let texts = columns
                .iter()
                .enumerate()
                .map(|(i, c)| shown(cell(row, columns, i), c, zone, whole[i]))
                .collect::<Vec<_>>();
            (r, texts)
        })
        .filter(|(_, texts)| {
            needle.is_empty()
                || texts.iter().any(|t| {
                    let text = t.to_lowercase();
                    text.contains(&needle) || text.replace(',', "").contains(&needle)
                })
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
                figure_with_money(sum, c.format, zone, whole[i])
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
    /// `part` shows its rows for what is held, and `full` all of them, which set its widths and
    /// how it writes money so that a press changes neither.
    pub(super) fn table(&self, part: &Part, full: &Part, at: &str) -> El {
        let Part::Table {
            columns,
            rows: Some(rows),
            search,
            filters,
            sort,
            group,
            totals,
            of,
            by,
            ..
        } = part
        else {
            unreachable!("only a filled table is drawn");
        };
        let Part::Table {
            rows: Some(full_rows),
            ..
        } = full
        else {
            unreachable!("filtering keeps a part's kind");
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
        let totals = totals.as_deref().unwrap_or_default();
        let mut whole: Vec<bool> = columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                if !matches!(c.format, Some(Format::Money)) {
                    return false;
                }
                let values: Vec<f64> = full_rows
                    .iter()
                    .filter_map(|row| match cell(row, columns, i) {
                        Some(Cell::Number(n)) => Some(*n),
                        _ => None,
                    })
                    .collect();
                values.iter().any(|n| n.abs() >= 100.0)
                    || (totals.contains(&c.id) && values.iter().sum::<f64>().abs() >= 100.0)
            })
            .collect();
        let group = group
            .as_ref()
            .and_then(|g| columns.iter().position(|c| c.id == *g));
        // A filtered subtotal can cross the threshold even when the unfiltered total
        // does not. Consider matches in both precisions before choosing one, so the
        // choice cannot erase the matches that caused it.
        for precision in [whole.clone(), vec![true; columns.len()]] {
            let matched = lines(columns, rows, ui, group, totals, self.zone, &precision);
            for (i, column) in columns.iter().enumerate() {
                if matches!(column.format, Some(Format::Money)) && totals.contains(&column.id) {
                    let sum: f64 = matched
                        .iter()
                        .filter_map(|line| match line {
                            Line::Row(index, _) => match cell(&rows[*index], columns, i) {
                                Some(Cell::Number(n)) => Some(*n),
                                _ => None,
                            },
                            _ => None,
                        })
                        .sum();
                    whole[i] |= sum.abs() >= 100.0;
                }
            }
        }
        for id in filters.iter().flatten() {
            if let Some(i) = columns.iter().position(|c| c.id == *id) {
                all = all.child(self.filter(columns, rows, i, at, ui, whole[i]));
            }
        }

        // The rows of a grouped table, pressed to hold the value in its `by` column.
        let marks = self.marks(part, of, by).and_then(|marks| {
            let by = columns.iter().position(|c| Some(&c.id) == by.as_ref())?;
            Some((by, marks))
        });
        let lines: Rc<[Line]> = lines(columns, rows, ui, group, totals, self.zone, &whole).into();

        let widths = fit_widths(full, self.width, self.zone, k);
        let width: f32 = widths.iter().sum();
        let gap = (self.width - width).max(0.0) / columns.len().saturating_sub(1).max(1) as f32;
        let header: Vec<TableColumn> = columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let number = c.kind == Some(ColumnKind::Number);
                let base = widths[i] + if i > 0 { gap } else { 0.0 };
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
        let text_headers: Vec<(String, String)> = columns
            .iter()
            .enumerate()
            .filter(|(i, c)| *i > 0 && c.kind != Some(ColumnKind::Number))
            .map(|(_, c)| (c.id.clone(), c.title.clone()))
            .collect();
        table = table.header_cell(move |_: &S, id, k| {
            text_headers
                .iter()
                .find(|(key, _)| key == id)
                .map(|(_, title)| {
                    col().pl(gap).child(
                        rune::text(title.clone())
                            .font(k.ty.text_small_medium)
                            .color(k.c.text_muted)
                            .single_line(),
                    )
                })
        });
        let mut style = TableStyle::from_kit(k);
        style.cell_pad = 0.0;
        table = table.style(style);
        for column in &header {
            table = table.column(column.clone());
        }
        let head = table
            .header(self.s, k)
            .w_full()
            .fill(if self.in_panel {
                k.c.layer_01
            } else {
                k.c.bg_base
            })
            .sticky_top(0.0);

        let header: Rc<[TableColumn]> = header.into();
        let numbers: Vec<bool> = columns
            .iter()
            .map(|c| c.kind == Some(ColumnKind::Number))
            .collect();
        let (keys, drawn) = (Rc::clone(&lines), Rc::clone(&lines));
        let (keys_at, kit) = (at.to_owned(), k.clone());
        let measure_at = at.to_owned();
        let titles: Vec<String> = columns.iter().map(|c| c.title.clone()).collect();
        let body = col()
            .w_full()
            .key(format!("{at}.body"))
            .growth(GrowthSpec::default())
            .virtual_rows_key_with(
                lines.len(),
                row_height(part),
                move |_: &S, i, emit: &mut dyn FnMut(&str)| emit(&keys[i].key(&keys_at)),
                move |_: &S, i| {
                    let k = &kit;
                    let line = &drawn[i];
                    let (texts, mark) = match line {
                        Line::Group(name) => {
                            let name = if name.is_empty() { "None" } else { name };
                            return col().w_full().py(8.0).fill(k.c.layer_01).child(
                                wrapped(name.to_owned())
                                    .font(k.ty.ui_medium)
                                    .color(k.c.text_base),
                            );
                        }
                        Line::Row(_, texts) => (texts, marks.as_ref()),
                        Line::Totals(texts) => (texts, None),
                    };
                    let strong = matches!(line, Line::Totals(_));
                    let dims = mark.is_some_and(|(by, marks)| marks.dims(&texts[*by]));
                    let color = if dims { k.c.text_faint } else { k.c.text_base };
                    let mut all = row()
                        .w_full()
                        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak);
                    for (i, ((c, number), t)) in header.iter().zip(&numbers).zip(texts).enumerate()
                    {
                        let font = if strong { k.ty.ui_medium } else { k.ty.ui };
                        let font = if *number {
                            font.features("'tnum' 1")
                        } else {
                            font
                        };
                        let text = wrapped(t.clone()).font(font).color(color);
                        let mut cell = col()
                            .py(6.0)
                            .pl(if i > 0 && !number { gap } else { 0.0 })
                            .child(text);
                        if *number {
                            cell = cell.items_end();
                        }
                        all = all.child(c.size_el(cell, None));
                    }
                    let Some((by, marks)) = mark else {
                        return all;
                    };
                    let figures = titles.iter().zip(texts).enumerate();
                    let figures: Vec<String> = figures
                        .filter(|(i, _)| i != by)
                        .map(|(_, (title, text))| format!("{title} {text}"))
                        .collect();
                    let said = format!("{}: {}", texts[*by], figures.join(", "));
                    marks.press(all.min_h(target()).center_y(), &texts[*by], said)
                },
            )
            .on_layout_tx(move |s: &mut S, [_, _, _, height], tx| {
                let view = get_mut(s);
                let held = !view.holds.is_empty();
                let heights = &mut view.table_content_heights;
                if heights
                    .get(&measure_at)
                    .is_some_and(|old| settled(*old, height, held))
                {
                    tx.live_only();
                } else {
                    heights.insert(measure_at.clone(), height);
                }
            });
        let scroll = if full_rows.len() > 20 {
            col().w_full().max_h(HEIGHT + self.table_extra).scroll_xy()
        } else {
            col().w_full().scroll_x()
        };
        let scroll = scroll
            .key(format!("{at}.scroll"))
            .child(col().w_full().min_w(width).child(head).child(body));
        all = all.child(scroll);
        if !lines.iter().any(|l| matches!(l, Line::Row(..))) {
            all = all.child(weak("No rows", k));
        }
        all
    }

    /// One filtered column: a fold naming what it is held to, over every value it can be.
    fn filter(
        &self,
        columns: &[Column],
        rows: &[Row],
        i: usize,
        at: &str,
        ui: &TableUi,
        whole: bool,
    ) -> El {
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
                .map(|r| shown(cell(r, columns, i), column, self.zone, whole))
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

/// Whether a measured height leaves the `old` one, which places the panels under it, as it is.
/// While a value is held it only grows, so that a press never moves them up.
pub(super) fn settled(old: f32, height: f32, held: bool) -> bool {
    (old - height).abs() < 0.5 || (held && height < old)
}

fn choice_key(prefix: &str, value: Option<&str>) -> String {
    match value {
        None => prefix.to_owned(),
        Some(v) => format!("{prefix}={v}"),
    }
}
