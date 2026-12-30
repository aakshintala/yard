//! System's tabs: Overview, Work, Machines, Fuel and Reports (console-api.md, "System"). Which of them is
//! open and whether Work's "Rounds and waits" fold and Machines' "Check times by repo" fold are,
//! all kept while the app runs, what each
//! tab counts and holds, and the page under the head. The row and the layout are `tabbed.rs`'s.

use rune::{El, Tx, col};
use rune_kit::Kit;

use super::system::{self, System};
use super::tabbed::{self, Measure, Page, Pill};
use super::{Device, Screen, State, reports, system_page, system_work};
use crate::client::system as client;

/// The scrolling area's key, the same for every tab.
const MAIN: &str = "system-list";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Tab {
    #[default]
    Overview,
    Work,
    Machines,
    Fuel,
    Reports,
}

impl Tab {
    pub(super) const ALL: [Tab; 5] = [
        Tab::Overview,
        Tab::Work,
        Tab::Machines,
        Tab::Fuel,
        Tab::Reports,
    ];

    fn name(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Work => "Work",
            Tab::Machines => "Machines",
            Tab::Fuel => "Fuel",
            Tab::Reports => "Reports",
        }
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Tab::Overview => "system-tab-overview",
            Tab::Work => "system-tab-work",
            Tab::Machines => "system-tab-machines",
            Tab::Fuel => "system-tab-fuel",
            Tab::Reports => "system-tab-reports",
        }
    }

    /// The count beside its name: the tickets, machines and subscriptions it lists. A zero is
    /// left off.
    fn count(self, sys: &client::System) -> Option<usize> {
        let n = match self {
            Tab::Overview | Tab::Reports => 0,
            Tab::Work => system_work::work_count(sys),
            Tab::Machines => sys.hosts.len(),
            Tab::Fuel => sys.quota.len(),
        };
        (n > 0).then_some(n)
    }

    /// The tab that holds the section keyed `key`.
    pub(super) fn holding(key: &str) -> Tab {
        match key {
            "system-machines" => Tab::Machines,
            "system-fuel" => Tab::Fuel,
            k if k.starts_with("rounds") || k == "system-work" || k == "system-phases" => Tab::Work,
            _ => Tab::Overview,
        }
    }
}

/// What the owner last left open on System: kept while the app runs, through leaving the screen
/// and coming back (D-1541-1).
#[derive(Clone, Copy, Default)]
pub(super) struct Kept {
    pub(crate) tab: Tab,
    /// Work's "Rounds and waits" fold.
    pub(crate) rounds_open: bool,
    /// Machines' "Check times by repo" fold.
    pub(crate) checks_open: bool,
}

impl Kept {
    /// The rounds report is read only while its fold is open on the open tab.
    pub(super) fn rounds_wanted(self) -> bool {
        self.tab == Tab::Work && self.rounds_open
    }
}

fn keep(st: &mut State, set: impl FnOnce(&mut Kept)) {
    set(&mut st.system_kept);
    for (_, s) in &mut st.screens {
        if let Screen::System(s) = s {
            s.kept = st.system_kept;
        }
    }
}

/// Opens `tab`. Its content starts at its top; a head scrolled off a short window stays off.
fn select(st: &mut State, tab: Tab, tx: &mut Tx) {
    let Some(s) = system::find(st) else { return };
    if s.kept.tab == tab {
        return;
    }
    let y = s.room.start();
    tx.scroll_to_instant(MAIN, 0.0, y);
    keep(st, |kept| kept.tab = tab);
    reports::start(st);
    system::read_rounds(st);
}

fn select_at(st: &mut State, _: u64, index: usize, tx: &mut Tx) {
    if let Some(tab) = Tab::ALL.get(index) {
        select(st, *tab, tx);
    }
}

/// Opens or shuts the rounds fold; opening it reads the report.
pub(super) fn toggle_rounds(st: &mut State) {
    let open = !st.system_kept.rounds_open;
    keep(st, |kept| kept.rounds_open = open);
    system::read_rounds(st);
}

/// Opens or shuts Machines' check times fold.
pub(super) fn toggle_checks(st: &mut State) {
    keep(st, |kept| kept.checks_open = !kept.checks_open);
}

/// Opens the tab holding the section keyed `key`, and for a part of the rounds report its fold,
/// scrolled to it.
pub(super) fn open_section(st: &mut State, key: &'static str, tx: &mut Tx) {
    select(st, Tab::holding(key), tx);
    if key.starts_with("rounds") {
        if !st.system_kept.rounds_open {
            toggle_rounds(st);
        }
        tx.scroll_center_in_instant(MAIN, key.to_owned());
    }
}

/// Keeps a new measure of the page. It is built again only when the window becomes short or
/// stops being so: the handler runs on every frame of a scroll.
fn measured(st: &mut State, _: u64, m: Measure, tx: &mut Tx) {
    if !system::find(st).is_some_and(|s| s.room.take(m)) {
        tx.live_only();
    }
}

/// The page under System's header: the status block, the tabs and the open tab.
pub(super) fn page(s: &System, sys: &client::System, device: &Device, k: &Kit) -> El {
    let spec = Page {
        at: 0,
        area: "system-area",
        head: "system-head",
        bar: "system-tab-bar",
        row: "system-tabs",
        panel: "system-panel",
        main: MAIN,
        label: "System",
        width: system::MOST_WIDE,
        side: 16.0,
        // The week and the standing rows bring their own side padding.
        panel_side: if s.kept.tab == Tab::Reports {
            0.0
        } else {
            16.0
        },
        select: select_at,
        measure: measured,
    };
    let pills = Tab::ALL
        .map(|tab| Pill {
            key: tab.key(),
            name: tab.name(),
            count: tab.count(sys),
        })
        .into();
    let open = Tab::ALL
        .iter()
        .position(|tab| *tab == s.kept.tab)
        .unwrap_or(0);
    let head = system_page::block(s, sys, &s.origin, device, k)
        .pt(8.0)
        .pb(4.0);
    let body = col()
        .w_full()
        .gap(16.0)
        .children(system_page::body(s.kept.tab, s, sys, device, k));
    tabbed::page(spec, &s.room, pills, open, head, body, device, k)
}
