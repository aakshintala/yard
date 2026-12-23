//! The ticket page's tabs: Overview, Activity, Decisions and Runs (console-api.md, "The ticket
//! page"). The row under the head, which of them is open, and the page's layout: the head and the
//! tabs stay while the content scrolls, and in a window too short for that the head scrolls away
//! and the tabs stay.

use rune::{El, FocusGroupAxis, FocusGroupMove, ScrollSpec, Tx, col, row, text};
use rune_kit::Kit;

use super::{Ticket, find};
use crate::client::ticket::Detail;
use crate::ui::{Device, Screen, State, card};

/// The widest the page's one column goes.
pub(super) const WIDTH: f32 = 760.0;

/// The scrolling area's key: one for every tab, so that focus stays in the row when a short window
/// scrolls the tabs with the content.
const MAIN: &str = "ticket-main";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tab {
    #[default]
    Overview,
    Activity,
    Decisions,
    Runs,
}

impl Tab {
    pub(super) const ALL: [Tab; 4] = [Tab::Overview, Tab::Activity, Tab::Decisions, Tab::Runs];

    pub(super) fn name(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Activity => "Activity",
            Tab::Decisions => "Decisions",
            Tab::Runs => "Runs",
        }
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Tab::Overview => "ticket-tab-overview",
            Tab::Activity => "ticket-tab-activity",
            Tab::Decisions => "ticket-tab-decisions",
            Tab::Runs => "ticket-tab-runs",
        }
    }

    /// The count beside its name: the phases, the rulings, the runs listed. A zero is left off.
    fn count(self, t: &Ticket, d: &Detail) -> Option<usize> {
        let n = match self {
            Tab::Overview => 0,
            Tab::Activity => d.phases.len(),
            Tab::Decisions => d.decisions.len(),
            Tab::Runs => t.runs.as_ref().map_or(0, Vec::len),
        };
        (n > 0).then_some(n)
    }
}

/// What the page last measured, which says whether the window is too short for the head to stay.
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

impl Room {
    /// Whether the head and the tabs would leave the content under half the height. Nothing
    /// measured yet is not short.
    pub(super) fn short(&self) -> bool {
        self.all > 0.0 && self.head > 0.0 && self.head + self.tabs > self.all / 2.0
    }

    /// Where the content starts once a tab is opened: its top, with a head scrolled off a short
    /// window kept off.
    fn start(&self) -> f32 {
        if self.short() { (self.top - self.head_top).clamp(0.0, self.head) } else { 0.0 }
    }
}

/// Keeps a new measure of the page at `at`. The page is built again only when the window becomes
/// short or stops being so: the handler runs on every frame of a scroll.
fn measured(st: &mut State, at: u64, tx: &mut Tx, set: impl Fn(&mut Room)) {
    let Some(t) = find(st, at) else { return tx.live_only() };
    let was = t.room.short();
    set(&mut t.room);
    if t.room.short() == was {
        return tx.live_only();
    }
    // The decision a link opened the page at moves with the head.
    if let Some(d) = &t.sought {
        tx.scroll_into_view(format!("decision-{d}"));
    }
}

/// Opens `tab` of the page at `at`, and keeps it as that ticket's: every page of the ticket shows
/// it, as does the next one opened. The content starts at its top; a head scrolled off a short
/// window stays off.
pub(super) fn select(st: &mut State, at: u64, tab: Tab, tx: &mut Tx) {
    let Some(t) = find(st, at) else { return };
    if t.tab == tab {
        return;
    }
    let y = t.room.start();
    let id = t.id.clone();
    t.sought = None;
    tx.scroll_to_instant(MAIN, 0.0, y);
    keep(st, &id, tab);
}

/// Keeps `tab` as ticket `id`'s open one, for as long as the app runs.
pub(super) fn keep(st: &mut State, id: &str, tab: Tab) {
    st.ticket_tabs.insert(id.to_owned(), tab);
    for (_, s) in &mut st.screens {
        if let Screen::Ticket(t) = s
            && t.id == id
        {
            t.tab = tab;
        }
    }
}

/// The row of tabs: one stop for Tab, with the arrows, Home and End moving between them and
/// opening the one they reach.
fn tabs(t: &Ticket, d: &Detail, at: u64, k: &Kit) -> El {
    let mut bar = row()
        .key("ticket-tabs")
        .w_full()
        .py(8.0)
        .gap(4.0)
        .scroll_x()
        .role("tablist")
        .label("Ticket")
        .focus_group()
        .focus_group_axis(FocusGroupAxis::Horizontal)
        .focus_group_active(t.tab.key())
        .on_focus_group_move(move |st: &mut State, to: FocusGroupMove, tx: &mut Tx| {
            if let Some(tab) = Tab::ALL.get(to.index) {
                select(st, at, *tab, tx);
            }
        });
    for tab in Tab::ALL {
        let on = t.tab == tab;
        let count = tab.count(t, d).map(|n| n.to_string());
        let label = match &count {
            Some(n) => format!("{} {n}", tab.name()),
            None => tab.name().to_owned(),
        };
        let mut pill = row()
            .key(tab.key())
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
            .controls("ticket-panel")
            .on_press(move |st: &mut State, tx: &mut Tx| select(st, at, tab, tx))
            .child(
                text(tab.name())
                    .font(if on { k.ty.small_medium } else { k.ty.small })
                    .color(k.c.text_base),
            );
        if let Some(n) = count {
            pill = pill.child(text(n).font(k.ty.small).color(k.c.text_muted));
        }
        bar = bar.child(pill);
    }
    bar
}

/// The page under its header: `head`, the tabs, and the open tab's `body`, in one centred column.
pub(super) fn page(t: &Ticket, d: &Detail, head: El, body: El, device: &Device, k: &Kit) -> El {
    let at = t.at;
    let side = if device.pane[0] >= crate::ui::WIDE { 24.0 } else { 16.0 };
    let column = move |inner: El| {
        row().w_full().justify_center().child(col().w_full().max_w(WIDTH).px(side).child(inner))
    };
    let head = column(head).key("ticket-head").on_layout_tx(move |st: &mut State, [_, y, _, h], tx| {
        measured(st, at, tx, |r| {
            r.head = h;
            r.head_top = y;
        });
    });
    let tabs = column(tabs(t, d, at, k))
        .key("ticket-tab-bar")
        .fill(k.c.bg_base)
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
        .on_layout_tx(move |st: &mut State, [_, _, _, h], tx| measured(st, at, tx, |r| r.tabs = h));
    let panel = column(body)
        .key("ticket-panel")
        .role("tabpanel")
        .label(t.tab.name())
        .pt(20.0)
        .pb(24.0);
    let scroller = |inner: El| {
        let main = col()
            .key(MAIN)
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(inner);
        card::follow(main, device)
    };
    let area = col().key("ticket-area").w_full().grow(1.0).min_h(0.0).on_layout_tx(
        move |st: &mut State, [_, y, _, h], tx| {
            measured(st, at, tx, |r| {
                r.all = h;
                r.top = y;
            });
        },
    );
    if t.room.short() {
        area.child(scroller(col().w_full().child(head).child(tabs.sticky_top(0.0)).child(panel)))
    } else {
        area.child(head).child(tabs).child(scroller(panel))
    }
}
