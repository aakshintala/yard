//! A page with a head and a row of tabs, as the ticket page and System have one (console-api.md,
//! "The ticket page" and "System"): the head and the tabs stay while the content scrolls, and in a
//! window too short for that the head scrolls away and the tabs stay.

use rune::{El, FocusGroupAxis, FocusGroupMove, ScrollSpec, Tx, col, row, text};
use rune_kit::Kit;

use super::{Device, State, card};

/// What a page last measured, which says whether the window is too short for the head to stay.
#[derive(Clone, Copy, Default)]
pub(super) struct Room {
    /// The height under the header.
    all: f32,
    head: f32,
    tabs: f32,
    /// Where the area under the header starts, and where the head does: above it by what is
    /// scrolled off.
    top: f32,
    head_top: f32,
}

/// One part of the page as drawn.
#[derive(Clone, Copy)]
pub(super) enum Measure {
    Area { top: f32, height: f32 },
    Head { top: f32, height: f32 },
    Tabs(f32),
}

impl Room {
    /// Whether the head and the tabs would leave the content under half the height. Nothing
    /// measured yet is not short.
    pub(super) fn short(&self) -> bool {
        self.all > 0.0 && self.head > 0.0 && self.head + self.tabs > self.all / 2.0
    }

    /// Where the content starts once a tab is opened: its top, with a head scrolled off a short
    /// window kept off.
    pub(super) fn start(&self) -> f32 {
        if self.short() {
            (self.top - self.head_top).clamp(0.0, self.head)
        } else {
            0.0
        }
    }

    /// Keeps a measure. Returns whether the window became short or stopped being so.
    pub(super) fn take(&mut self, m: Measure) -> bool {
        let was = self.short();
        match m {
            Measure::Area { top, height } => (self.top, self.all) = (top, height),
            Measure::Head { top, height } => (self.head_top, self.head) = (top, height),
            Measure::Tabs(height) => self.tabs = height,
        }
        self.short() != was
    }
}

/// One tab of the row.
pub(super) struct Pill {
    pub(crate) key: &'static str,
    pub(crate) name: &'static str,
    /// The count beside its name; a zero is left off by the page.
    pub(crate) count: Option<usize>,
}

/// What tells one tabbed page from another.
pub(super) struct Page {
    /// The id of the screen, handed back to `select` and `measure`.
    pub(crate) at: u64,
    /// The keys of the area under the header, the head, the tabs' bar, the row in it, the open
    /// tab's panel and the scrolling area. That last is one for every tab, so that focus stays in
    /// the row when a short window scrolls the tabs with the content.
    pub(crate) area: &'static str,
    pub(crate) head: &'static str,
    pub(crate) bar: &'static str,
    pub(crate) row: &'static str,
    pub(crate) panel: &'static str,
    pub(crate) main: &'static str,
    /// The row's accessible name.
    pub(crate) label: &'static str,
    /// The widest the one column goes, its sides included, and the space at each side.
    pub(crate) width: f32,
    pub(crate) side: f32,
    /// The space at each side of the open tab's content: 0 for content that brings its own.
    pub(crate) panel_side: f32,
    /// Opens the tab at this place in the row.
    pub(crate) select: fn(&mut State, u64, usize, &mut Tx),
    pub(crate) measure: fn(&mut State, u64, Measure, &mut Tx),
}

/// The row of tabs: one stop for Tab, with the arrows, Home and End moving between them and
/// opening the one they reach.
fn tabs(p: &Page, pills: Vec<Pill>, open: usize, k: &Kit) -> El {
    let (at, select) = (p.at, p.select);
    let mut bar = row()
        .key(p.row)
        .w_full()
        .py(8.0)
        .gap(4.0)
        .scroll_x()
        .role("tablist")
        .label(p.label)
        .focus_group()
        .focus_group_axis(FocusGroupAxis::Horizontal)
        .focus_group_active(pills[open].key)
        .on_focus_group_move(move |st: &mut State, to: FocusGroupMove, tx: &mut Tx| {
            select(st, at, to.index, tx);
        });
    for (i, pill) in pills.into_iter().enumerate() {
        let on = i == open;
        let count = pill.count.map(|n| n.to_string());
        let label = match &count {
            Some(n) => format!("{} {n}", pill.name),
            None => pill.name.to_owned(),
        };
        let mut tab = row()
            .key(pill.key)
            .shrink_by(0.0)
            .min_h(32.0)
            .px(10.0)
            .gap(6.0)
            .radius(16.0)
            .center_y()
            .fill(if on { k.c.bg_deep } else { k.c.bg_base })
            .role("tab")
            .label(label)
            .a11y_selected(on)
            .focusable(true)
            .controls(p.panel)
            .on_press(move |st: &mut State, tx: &mut Tx| select(st, at, i, tx))
            .child(
                text(pill.name)
                    .font(if on { k.ty.small_medium } else { k.ty.small })
                    .color(k.c.text_base),
            );
        if let Some(n) = count {
            tab = tab.child(text(n).font(k.ty.small).color(k.c.text_muted));
        }
        bar = bar.child(tab);
    }
    bar
}

/// The page under its header: `head`, the tabs with the one at `open` open, and that tab's
/// `body`, in one centred column.
#[allow(clippy::too_many_arguments)]
pub(super) fn page(
    p: Page,
    room: &Room,
    pills: Vec<Pill>,
    open: usize,
    head: El,
    body: El,
    device: &Device,
    k: &Kit,
) -> El {
    let (at, measure) = (p.at, p.measure);
    let (width, side) = (p.width, p.side);
    let column_with = move |inner: El, side: f32| {
        row()
            .w_full()
            .justify_center()
            .child(col().w_full().max_w(width).px(side).child(inner))
    };
    let column = move |inner: El| column_with(inner, side);
    let name = pills[open].name;
    let head =
        column(head)
            .key(p.head)
            .on_layout_tx(move |st: &mut State, [_, top, _, height], tx| {
                measure(st, at, Measure::Head { top, height }, tx);
            });
    let bar = column(tabs(&p, pills, open, k))
        .key(p.bar)
        .fill(k.c.bg_base)
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
        .on_layout_tx(move |st: &mut State, [_, _, _, height], tx| {
            measure(st, at, Measure::Tabs(height), tx)
        });
    let panel = column_with(body, p.panel_side)
        .key(p.panel)
        .role("tabpanel")
        .label(name)
        .pt(20.0)
        .pb(24.0);
    let main = p.main;
    let scroller = |inner: El| {
        let main = col()
            .key(main)
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(inner);
        card::follow(main, device)
    };
    let area = col()
        .key(p.area)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .on_layout_tx(move |st: &mut State, [_, top, _, height], tx| {
            measure(st, at, Measure::Area { top, height }, tx);
        });
    if room.short() {
        area.child(scroller(
            col()
                .w_full()
                .child(head)
                .child(bar.sticky_top(0.0))
                .child(panel),
        ))
    } else {
        area.child(head).child(bar).child(scroller(panel))
    }
}
