//! System's Reports tab (console-api.md, "Reports"; app.md, "Reports"): each repo's standing
//! report, a row with its status mark and age, above The week (`report/week.rs`); with no report
//! written, The week alone. A row opens its report where a thread opens. What the tab shows is
//! read while it is the open tab and dropped when another is.

use rune::{El, col, row, text};
use rune_kit::Kit;

use super::report::week::{self, Week};
use super::settings::{heading, note};
use super::system_page::{self, Mark, mark};
use super::system_tabs::Tab;
use super::{Device, Screen, State, home, report, system};
use crate::client::reports::{self, Listed, Range};
use crate::ui::Fit as _;

/// A standing report older than this carries the watch mark (console-api.md, "An old report").
pub(super) const OLD: i64 = 24 * 3_600_000;

/// What the open tab has read.
pub(super) struct Reports {
    pub(super) list: List,
    pub(super) week: Week,
    /// The number of the newest list read taken in, or of the tab's opening before any: an
    /// answer to an older read lands nowhere.
    listed: u64,
}

pub(super) enum List {
    Loading,
    Ready(Vec<Listed>),
    Failed,
}

/// Opens System on its Reports tab: what anything that opened the Reports page opens now.
pub(crate) fn open(st: &mut State) {
    st.system_kept.tab = Tab::Reports;
    system::open(st);
}

/// Reads what the tab shows when it is the open one, on this week; drops it when it is not.
pub(super) fn start(st: &mut State) {
    let Some(origin) = st.kept() else { return };
    let Some(s) = system::find(st) else { return };
    if s.kept.tab != Tab::Reports {
        s.reports = None;
        return;
    }
    if s.reports.is_some() {
        return;
    }
    let week = Week::new();
    let token = week.token;
    s.reports = Some(Reports {
        list: List::Loading,
        week,
        listed: week::fresh(),
    });
    read(st, origin);
    week::fetch(st, Range::Week, token);
}

fn open_tabs(st: &mut State) -> impl Iterator<Item = &mut Reports> {
    st.screens.iter_mut().filter_map(|(_, s)| match s {
        Screen::System(s) => s.reports.as_mut(),
        _ => None,
    })
}

fn read(st: &mut State, origin: String) {
    let asked = week::fresh();
    super::run(
        st,
        move |f| reports::standing(f, &origin),
        move |st, answer, _| {
            for r in open_tabs(st) {
                if asked < r.listed {
                    continue;
                }
                r.listed = asked;
                r.list = match (&answer, &r.list) {
                    (Ok(list), _) => List::Ready(list.clone()),
                    // A read again that fails leaves the list drawn.
                    (Err(_), List::Ready(_)) => continue,
                    (Err(_), _) => List::Failed,
                };
            }
        },
    );
}

/// What the tests wait on: the open tab's list and week have had their first reads.
#[cfg(test)]
pub(crate) fn settled(st: &State) -> bool {
    !st.screens.iter().any(|(_, s)| {
        matches!(s, Screen::System(s) if s.reports.as_ref().is_some_and(|r| {
            matches!(r.list, List::Loading) || matches!(r.week.read, report::Read::Loading)
        }))
    })
}

/// Reads again on Home's schedule what the open tab shows, and the standing report open
/// with it.
pub(super) fn tick(st: &mut State) -> bool {
    let open = !super::rail_covers(st)
        && matches!(super::layout::main_screen(st), Screen::System(_))
        && open_tabs(st).any(|r| !matches!(r.list, List::Loading));
    let mut started = report::tick(st);
    if open && let Some(origin) = st.kept() {
        read(st, origin);
        started = true;
    }
    started
}

/// The mark a listed report carries: its state's, or the watch mark once it is old.
pub(super) fn state_mark(state: reports::State) -> Mark {
    match state {
        reports::State::Good => Mark::Good,
        reports::State::Watch => Mark::Watch,
        reports::State::Bad => Mark::Bad,
    }
}

/// A row's key: `reports-<owner>-<name>`.
fn key(repo: &str) -> String {
    format!("reports-{}", repo.replace('/', "-"))
}

fn row_of(l: &Listed, now: i64, k: &Kit) -> El {
    let old = now - l.at > OLD;
    let m = if old {
        Mark::Watch
    } else {
        state_mark(l.state)
    };
    let age = crate::time::ago(l.at, now);
    let (repo, title) = (l.repo.clone(), l.title.clone());
    let press = move |st: &mut State| report::open_standing(st, &repo, &title);
    home::press_row(key(&l.repo), format!("{}, {age}", l.title), press)
        .child(mark(m, k))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(l.title.clone())
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base)
                        .w_full()
                        .fit(k),
                )
                .child(
                    text(l.line.clone())
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .w_full()
                        .fit(k),
                ),
        )
        .child(text(age).font(k.ty.small).color(k.c.text_muted))
}

/// The tab's content: the standing reports, when one is written, above The week.
pub(super) fn view(r: &Reports, k: &Kit, device: &Device) -> El {
    let now = (device.now)();
    let mut out = col().key("reports-list").w_full();
    if r.week.repos.len() > 1 {
        let repos = &r.week.repos;
        let mut choices: Vec<_> = repos
            .iter()
            .map(|repo| (super::tickets::repo::name(repo, repos), Some(repo.clone())))
            .collect();
        choices.sort_by_cached_key(|(name, _)| name.to_lowercase());
        choices.insert(0, ("All repos".into(), None));
        let mut bar = row()
            .key("reports-repos")
            .w_full()
            .px(16.0)
            .py(8.0)
            .gap(4.0)
            .scroll_x()
            .role("tablist")
            .label("Repo");
        for (name, repo) in choices {
            let on = r.week.repo == repo;
            let key = format!("reports-repo-{}", repo.as_deref().unwrap_or("all"));
            let label = repo.clone().unwrap_or_else(|| name.clone());
            bar = bar.child(
                row()
                    .key(key)
                    .shrink_by(0.0)
                    .min_h(28.0)
                    .px(12.0)
                    .radius(14.0)
                    .center_y()
                    .fill(if on { k.c.bg_deep } else { k.c.bg_base })
                    .role("tab")
                    .label(label)
                    .a11y_selected(on)
                    .focusable(true)
                    .on_press(move |st: &mut State| week::choose_repo(st, repo.clone()))
                    .child(
                        text(name)
                            .font(if on { k.ty.small_medium } else { k.ty.small })
                            .color(k.c.text_base),
                    ),
            );
        }
        out = out.child(bar);
    }
    let listed = match &r.list {
        List::Loading => false,
        List::Failed => {
            out = out
                .child(heading("Standing", k))
                .child(note("Could not read it", k));
            true
        }
        List::Ready(l)
            if !l
                .iter()
                .any(|l| r.week.repo.as_deref().is_none_or(|repo| repo == l.repo)) =>
        {
            false
        }
        List::Ready(l) => {
            out = out.child(heading("Standing", k)).children(
                l.iter()
                    .filter(|l| r.week.repo.as_deref().is_none_or(|repo| repo == l.repo))
                    .map(|l| row_of(l, now, k)),
            );
            true
        }
    };
    if listed {
        out = out.child(heading("The week", k));
    }
    // The week fits its bars' labels to the column it is drawn in, not the window.
    let own = Device {
        pane: [system_page::content(device.pane[0]) + 32.0, device.pane[1]],
        ..device.clone()
    };
    out.child(
        col()
            .w_full()
            .max_w(report::MOST)
            .child(week::view(&r.week, k, &own)),
    )
}
