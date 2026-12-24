//! Reports' list (console-api.md, "Reports"; app.md, "Reports"): "Standing", one report per
//! repo with its status mark and age, and "Weekly", which holds "The week". On the Mac it sits
//! where a channel's list does and the report it opens where a thread does; on iPhone the report
//! is pushed over it.

use rune::{El, ScrollSpec, col, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::settings::{heading, note};
use super::system_page::{Mark, mark};
use super::{Device, Screen, State, home, report};
use crate::client::reports::{self, Listed};
use crate::ui::Fit as _;

/// A standing report older than this carries the watch mark (console-api.md, "An old report").
pub(super) const OLD: i64 = 24 * 3_600_000;

pub struct Reports {
    pub(super) read: Read,
}

pub(super) enum Read {
    Loading,
    Ready(Vec<Listed>),
    Failed,
}

/// Opens the list in place of what is open, and reads the standing reports.
pub fn open(st: &mut State) {
    let Some(origin) = st.kept() else { return };
    super::open_place(
        st,
        Screen::Reports(Reports {
            read: Read::Loading,
        }),
    );
    read(st, origin);
}

fn read(st: &mut State, origin: String) {
    super::run(
        st,
        move |f| reports::standing(f, &origin),
        |st, answer, _| {
            for (_, s) in &mut st.screens {
                if let Screen::Reports(r) = s {
                    r.read = match (&answer, &r.read) {
                        (Ok(list), _) => Read::Ready(list.clone()),
                        // A read again that fails leaves the list drawn.
                        (Err(_), Read::Ready(_)) => continue,
                        (Err(_), _) => Read::Failed,
                    };
                }
            }
        },
    );
}

/// What the tests wait on: no open list is still on its first read.
#[cfg(test)]
pub(crate) fn settled(st: &State) -> bool {
    !st.screens
        .iter()
        .any(|(_, s)| matches!(s, Screen::Reports(r) if matches!(r.read, Read::Loading)))
}

/// Reads the list again on Home's schedule while it is open, and the reports open with it.
pub(super) fn tick(st: &mut State) -> bool {
    let open = st
        .screens
        .iter()
        .any(|(_, s)| matches!(s, Screen::Reports(r) if !matches!(r.read, Read::Loading)));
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

/// A row's key: `reports-week`, or `reports-<owner>-<name>`.
fn key(repo: Option<&str>) -> String {
    match repo {
        None => "reports-week".into(),
        Some(r) => format!("reports-{}", r.replace('/', "-")),
    }
}

fn row_of(l: &Listed, now: i64, k: &Kit) -> El {
    let old = now - l.at > OLD;
    let m = if old { Mark::Watch } else { state_mark(l.state) };
    let age = crate::time::ago(l.at, now);
    let (repo, title) = (l.repo.clone(), l.title.clone());
    let press = move |st: &mut State| report::open_standing(st, &repo, &title);
    home::press_row(key(Some(&l.repo)), format!("{}, {age}", l.title), press)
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

pub fn view(r: &Reports, k: &Kit, back: bool, device: &Device) -> El {
    let mut bar = super::card::bar(device);
    if back {
        bar = bar.child(
            Button::new("Back")
                .variant(ButtonVariant::Ghost)
                .on_press(super::back)
                .build(k)
                .key("back"),
        );
    }
    let quiet = match &r.read {
        Read::Ready(l) => super::card::quiet(
            format!("{} standing, 1 weekly", l.len()),
            device,
            k,
        ),
        Read::Loading => super::card::waiting(false, device, k),
        Read::Failed => super::card::waiting(true, device, k),
    };
    bar = bar.child(super::card::words(
        super::card::title("Reports", device, k).fit(k),
        quiet,
    ));
    let now = (device.now)();
    let mut list = col().w_full().pb(16.0).child(heading("Standing", k));
    list = match &r.read {
        Read::Loading => list,
        Read::Failed => list.child(note("Could not read it", k)),
        Read::Ready(l) if l.is_empty() => list.child(note("No reports yet", k)),
        Read::Ready(l) => list.children(l.iter().map(|l| row_of(l, now, k))),
    };
    let week = home::press_row(key(None), "The week".into(), report::open_week).child(
        text("The week")
            .font(k.ty.ui_medium)
            .color(k.c.text_base)
            .grow(1.0)
            .min_w(0.0)
            .fit(k),
    );
    list = list.child(heading("Weekly", k)).child(week);
    col()
        .key("reports")
        .w_full()
        .h_full()
        .child(bar)
        .children(super::card::on(device).then(|| super::card::rule(device, k)))
        .child(super::card::follow(
            col()
                .key("reports-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
            device,
        ))
}
