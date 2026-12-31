//! The ticket page's tabs: Overview, Activity, Decisions and Runs (console-api.md, "The ticket
//! page"): which of them is open, and what each counts. The row and the page's layout are
//! `ui/tabbed.rs`'s.

use rune::{El, Tx};
use rune_kit::Kit;

use super::{Ticket, find};
use crate::client::ticket::Detail;
use crate::ui::tabbed::{self, Measure, Page, Pill};
use crate::ui::{Device, Screen, State};

/// The widest the page's one column goes.
pub(super) const WIDTH: f32 = 760.0;

/// The scrolling area's key: one for every tab, so that focus stays in the row when a short window
/// scrolls the tabs with the content.
const MAIN: &str = "ticket-main";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Tab {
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

/// Keeps a new measure of the page at `at`. The page is built again only when the window becomes
/// short or stops being so: the handler runs on every frame of a scroll.
fn measured(st: &mut State, at: u64, m: Measure, tx: &mut Tx) {
    // A keyboard resize changes the viewport, not the box's own layout. Reveal the whole
    // focused composer, including Send, rather than only Rune's focused caret.
    let focused = find(st, at)
        .and_then(|t| t.comments.thread())
        .map(|c| crate::ui::attach::Target::Reply(c.id));
    if st.boxed.is_some() && st.boxed == focused && matches!(m, Measure::Area { .. }) {
        tx.scroll_into_view("send");
    }
    let Some(t) = find(st, at) else {
        return tx.live_only();
    };
    if !t.room.take(m) {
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
    if tab == Tab::Overview {
        super::comments::refresh(st, at);
    }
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

/// The row's tab at `index`.
fn select_at(st: &mut State, at: u64, index: usize, tx: &mut Tx) {
    if let Some(tab) = Tab::ALL.get(index) {
        select(st, at, *tab, tx);
    }
}

/// The page under its header: `head`, the tabs, and the open tab's `body`, in one centred column.
pub(super) fn page(t: &Ticket, d: &Detail, head: El, body: El, device: &Device, k: &Kit) -> El {
    let side = if device.pane[0] >= crate::ui::WIDE {
        24.0
    } else {
        16.0
    };
    let spec = Page {
        at: t.at,
        area: "ticket-area",
        head: "ticket-head",
        bar: "ticket-tab-bar",
        row: "ticket-tabs",
        panel: "ticket-panel",
        main: MAIN,
        label: "Ticket",
        width: WIDTH,
        side,
        panel_side: side,
        select: select_at,
        measure: measured,
    };
    let pills = Tab::ALL
        .map(|tab| Pill {
            key: tab.key(),
            name: tab.name(),
            count: tab.count(t, d),
        })
        .into();
    let open = Tab::ALL.iter().position(|tab| *tab == t.tab).unwrap_or(0);
    tabbed::page(spec, &t.room, pills, open, head, body, device, k)
}
