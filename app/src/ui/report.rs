//! An open report (console-api.md, "Reports"): The week (`week.rs`) or a repo's standing report
//! (`standing.rs`). On the Mac it opens where a thread does, beside the list or over it on a
//! window too narrow for both (`ui::open_thread`); on iPhone it is pushed over the list.

mod standing;
mod week;

use rune::{El, ScrollSpec, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::settings::note;
use super::{Device, Screen, State};
use crate::client::reports::{self, Range};
use crate::ui::Fit as _;

/// A report is at most this wide (console-api.md, "Reports").
const MOST: f32 = 760.0;

pub struct Report {
    pub(super) kind: Kind,
}

pub(super) enum Kind {
    Week(week::Week),
    Standing(standing::Standing),
}

pub(super) enum Read<T> {
    Loading,
    Ready(T),
    Failed,
}

/// Opens The week on this week, and reads it.
pub fn open_week(st: &mut State) {
    if st.kept().is_none() {
        return;
    }
    super::open_thread(
        st,
        Screen::Report(Report {
            kind: Kind::Week(week::Week::new()),
        }),
    );
    week::fetch(st, Range::Week);
}

/// Opens `repo`'s standing report, named `title` until it is read, and reads it whole.
pub fn open_standing(st: &mut State, repo: &str, title: &str) {
    let Some(origin) = st.kept() else { return };
    super::open_thread(
        st,
        Screen::Report(Report {
            kind: Kind::Standing(standing::Standing::new(repo, title)),
        }),
    );
    let repo = repo.to_owned();
    super::run(
        st,
        move |f| (repo.clone(), reports::report(f, &origin, &repo)),
        |st, (repo, answer), _| {
            for s in standings(st) {
                if s.repo == repo {
                    s.read = match &answer {
                        Ok(r) => Read::Ready(Box::new(r.clone())),
                        Err(_) => Read::Failed,
                    };
                }
            }
        },
    );
}

/// Every open week.
fn weeks(st: &mut State) -> impl Iterator<Item = &mut week::Week> {
    st.screens.iter_mut().filter_map(|(_, s)| match s {
        Screen::Report(Report {
            kind: Kind::Week(w),
        }) => Some(w),
        _ => None,
    })
}

/// Every open standing report.
fn standings(st: &mut State) -> impl Iterator<Item = &mut standing::Standing> {
    st.screens.iter_mut().filter_map(|(_, s)| match s {
        Screen::Report(Report {
            kind: Kind::Standing(r),
        }) => Some(r),
        _ => None,
    })
}

pub fn view(r: &Report, k: &Kit, back: bool, device: &Device) -> El {
    let title = match &r.kind {
        Kind::Week(_) => "The week".to_owned(),
        Kind::Standing(s) => s.title().to_owned(),
    };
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
        text(title)
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .grow(1.0)
            .min_w(0.0)
            .fit(k),
    );
    let body = match &r.kind {
        Kind::Week(w) => week::view(w, k, device),
        Kind::Standing(s) => standing::view(s, k, device),
    };
    col().key("report").w_full().h_full().child(bar).child(
        col()
            .key("report-body")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(col().w_full().max_w(MOST).pb(16.0).child(body)),
    )
}

/// What a read that failed leaves.
fn failed(k: &Kit) -> El {
    note("Could not read it", k)
}

#[cfg(test)]
mod tests;
