//! A table drawn from Markdown in a window under 900 points (app.md, Tables):
//! its columns wrap to fit the text's width, first down to the library's floor and then down to
//! [`TABLE_MIN_COLUMN_NARROW`], and past that it scrolls sideways. Every place that builds
//! Markdown builds it through [`build`] or [`build_styled`], which also put the Copy button on its
//! code blocks ([`code`]).

use std::cell::Cell;

use rune::{El, el, row};
use rune_kit::{Kit, Markdown, MarkdownStyle};

use super::code::{self, Doc};

/// The narrowest a column with a longer word is drawn, in points at the default text size.
const TABLE_MIN_COLUMN_NARROW: f32 = 80.0;

/// The library's own floor, `MarkdownStyle::table_min_column`, which is tried first.
const LIBRARY_FLOOR: f32 = 120.0;

/// The library's default `table_fade`, for the edge a wide table runs out under.
const FADE: f32 = 24.0;

/// Flex factors are shares: scaled up so that a row's never add to less than one.
const SHARES: f32 = 1000.0;

thread_local! {
    static NARROW: Cell<bool> = const { Cell::new(false) };
}

/// Keeps whether the window is under 900 points, as this frame's layout reads it.
pub(super) fn window(width: f32) {
    NARROW.set(width < crate::ui::WIDE);
}

/// Whether `source` is drawn with its tables fitted, which needs its rows built every frame.
pub(super) fn fitted(source: &str) -> bool {
    NARROW.get() && source.contains('|')
}

/// `md`, the Markdown of `source`, built in the kit's style.
pub(super) fn build(md: Markdown, source: &str, doc: Doc, k: &Kit) -> El {
    drawn(code::framed(md, source, doc, k), source, None, false, k)
}

/// `md`, the Markdown of `source`, built in `style`.
pub(super) fn build_styled(
    md: Markdown,
    source: &str,
    style: MarkdownStyle,
    doc: Doc,
    k: &Kit,
) -> El {
    drawn(
        code::framed(md, source, doc, k),
        source,
        Some(style),
        false,
        k,
    )
}

/// [`build`] for `md` that has its own text hook, which must then have no key while
/// [`fitted`] is true: this leaves it in place.
pub(super) fn build_hooked(md: Markdown, source: &str, doc: Doc, k: &Kit) -> El {
    drawn(code::framed(md, source, doc, k), source, None, true, k)
}

fn drawn(md: Markdown, source: &str, style: Option<MarkdownStyle>, hooked: bool, k: &Kit) -> El {
    if !fitted(source) {
        return match style {
            Some(style) => md.style(style).build(k),
            None => md.build(k),
        };
    }
    let scale = k.ty.body.size / super::theme::kit(false).ty.body.size;
    let narrow = TABLE_MIN_COLUMN_NARROW * scale;
    let style = style
        .unwrap_or_else(|| MarkdownStyle::from_kit(k))
        .table_min_column(narrow.max(LIBRARY_FLOOR));
    // A row the library keeps between frames cannot be changed. It keeps none while a capturing
    // text hook has no key; this one draws nothing.
    let md = if hooked {
        md
    } else {
        let unkept = scale.to_bits();
        md.on_inline_text(move |_, _| {
            // Only a closure that holds something is taken to need a key.
            std::hint::black_box(unkept);
            Default::default()
        })
    };
    md.table_frame(move |table, _| fit(table, narrow))
        .style(style)
        .build(k)
}

/// A column as the library drew it: its content's width, its narrowest at the floor, and its
/// cells' side padding, all with that padding in.
#[derive(Clone, Copy)]
struct Column {
    natural: f32,
    floor: f32,
    pad: [f32; 2],
}

impl Column {
    fn of(cell: &El) -> Column {
        let pad = cell.style.padding();
        Column {
            natural: cell.style.size().width.value(),
            floor: cell.style.min_size().width.value(),
            pad: [pad.left.value(), pad.right.value()],
        }
    }

    /// The least it is drawn at, where `narrow` is the lower floor.
    fn least(self, narrow: f32) -> f32 {
        self.floor.min(narrow + self.pad[0] + self.pad[1])
    }

    /// `cell` sized so that a row's columns reach their floors together, and only once every
    /// one is there go down towards their least. Room past the floors goes to the columns with
    /// the most left to wrap.
    fn size(self, cell: El, narrow: f32) -> El {
        let least = self.least(narrow);
        let content = self.floor - self.pad[0] - self.pad[1];
        // Flexbox takes room from a cell by its factor times its basis less its padding.
        let shrink = if content > 0.0 {
            (self.floor - least) / content
        } else {
            0.0
        };
        cell.grow((self.natural - self.floor).max(0.0) * SHARES)
            .flex_basis(self.floor)
            .shrink_by(shrink * SHARES)
            .min_w(least)
            .max_w(self.natural)
    }
}

/// Whether `el` is a table's cell. A spacer the library puts where a row's last cells are empty
/// has a width and a floor too, and no children.
fn is_cell(el: &El) -> bool {
    !el.children.is_empty()
        && el.style.min_size().width.value() > 0.0
        && el.style.size().width.value() > 0.0
}

/// Whether `el` is a table's frame, which holds its rows.
fn is_frame(el: &El) -> bool {
    el.children
        .iter()
        .any(|row| row.children.iter().any(is_cell))
}

/// The table the library drew, fitted: its frame in a sideways viewport. The library's own
/// viewport, which `scroll_wide` gives, lays its content out at its natural width, so nothing in
/// it would wrap; without `scroll_wide` there is none, and the frame would be clipped.
fn fit(mut table: El, narrow: f32) -> El {
    let key = table.key.clone();
    let inner = if is_frame(&table) {
        frame(table, narrow)
    } else {
        match std::mem::take(&mut table.children).pop() {
            Some(inner) if is_frame(&inner) => frame(inner, narrow),
            // Not a table as the library draws one today: left as it is.
            other => {
                table.children.extend(other);
                return table;
            }
        }
    };
    // A row, so that the frame takes the text's width and, below its least, overflows it.
    let mut viewport = row()
        .w_full()
        .scroll_x()
        .scroll_edge_fade(FADE)
        .child(inner);
    viewport.key = key;
    viewport
}

/// `frame` as wide as the text, but no narrower than its columns at their least.
fn frame(mut frame: El, narrow: f32) -> El {
    // The header row has a cell for every column.
    let columns: Vec<Column> = frame
        .children
        .iter()
        .find(|row| row.children.iter().any(is_cell))
        .map(|row| {
            row.children
                .iter()
                .filter(|c| is_cell(c))
                .map(Column::of)
                .collect()
        })
        .unwrap_or_default();
    let natural: f32 = columns.iter().map(|c| c.natural).sum();
    let least: f32 = columns.iter().map(|c| c.least(narrow)).sum();
    // Its width as the library set it takes in the frame's own inset around the columns.
    let drawn = frame
        .style
        .size()
        .width
        .value()
        .max(frame.style.max_size().width.value())
        .max(natural);
    for row in &mut frame.children {
        if !row.children.iter().any(is_cell) {
            continue;
        }
        let mut cells = std::mem::take(&mut row.children)
            .into_iter()
            .filter(is_cell);
        row.children = columns
            .iter()
            .enumerate()
            .map(|(i, column)| {
                let cell = cells.next().unwrap_or_else(|| {
                    el().key(format!("e{i}"))
                        .pl(column.pad[0])
                        .pr(column.pad[1])
                        .a11y_hidden()
                });
                column.size(cell, narrow)
            })
            .collect();
    }
    // Over any `w_full` it was drawn with: in a sideways viewport a percentage is of the
    // content's natural width, so nothing would wrap.
    frame
        .w(drawn)
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(least + drawn - natural)
        .max_w(drawn)
}

#[cfg(test)]
mod tests;
