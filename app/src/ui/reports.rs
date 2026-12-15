//! Reports' list (console-api.md, "Reports"; app.md, "Reports"): "Standing", one report per
//! repo with its status mark and age, and "Weekly", which holds "The week". On the Mac it sits
//! where a channel's list does and the report it opens where a thread does; on iPhone the report
//! is pushed over it.

use rune::{El, ScrollSpec, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::settings::{heading, note};
use super::system_page::{Mark, mark};
use super::{Device, Screen, State, home, report};
use crate::client::reports::{self, Listed};
use crate::ui::Fit as _;

/// A standing report older than this carries the watch mark (console-api.md, "An old report").
pub(super) const OLD: i64 = 24 * 3_600_000;

pub struct Reports {
    read: Read,
}

enum Read {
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
    super::run(
        st,
        move |f| reports::standing(f, &origin),
        |st, answer, _| {
            for (_, s) in &mut st.screens {
                if let Screen::Reports(r) = s {
                    r.read = match &answer {
                        Ok(list) => Read::Ready(list.clone()),
                        Err(_) => Read::Failed,
                    };
                }
            }
        },
    );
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
    let mut bar = row().w_full().min_h(48.0).px(16.0).gap(8.0).center_y();
    if back {
        bar = bar.child(
            Button::new("Back")
                .variant(ButtonVariant::Ghost)
                .on_press(super::back)
                .build(k)
                .key("back"),
        );
    }
    bar = bar.child(
        text("Reports")
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .grow(1.0)
            .min_w(0.0)
            .fit(k),
    );
    let now = (device.now)();
    let mut list = col().w_full().pb(16.0).child(heading("Standing", k));
    list = match &r.read {
        Read::Loading => list,
        Read::Failed => list.child(note("Could not read it", k)),
        Read::Ready(l) if l.is_empty() => list.child(note("None", k)),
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
    col().key("reports").w_full().h_full().child(bar).child(
        col()
            .key("reports-list")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(list),
    )
}
