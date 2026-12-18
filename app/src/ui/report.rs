//! An open report (console-api.md, "Reports"): The week (`week.rs`) or a repo's standing report
//! (`standing.rs`). On the Mac it opens where a thread does, beside the list or over it on a
//! window too narrow for both (`ui::open_thread`); on iPhone it is pushed over the list.

mod standing;
mod week;

use rune::{El, ScrollSpec, col};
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
    let new = week::Week::new();
    let token = new.token;
    super::open_thread(
        st,
        Screen::Report(Report {
            kind: Kind::Week(new),
        }),
    );
    week::fetch(st, Range::Week, token);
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
    read_standing(st, &origin, repo);
}

/// Reads `repo`'s report; a failed read leaves one already drawn.
fn read_standing(st: &mut State, origin: &str, repo: &str) {
    let (origin, repo) = (origin.to_owned(), repo.to_owned());
    super::run(
        st,
        move |f| (repo.clone(), reports::report(f, &origin, &repo)),
        |st, (repo, answer), _| {
            for s in standings(st) {
                if s.repo == repo {
                    s.read = match (&answer, &s.read) {
                        (Ok(r), _) => Read::Ready(Box::new(r.clone())),
                        (Err(_), Read::Ready(_)) => continue,
                        (Err(_), _) => Read::Failed,
                    };
                }
            }
        },
    );
}

/// Reads again what an open report shows, on the lists' schedule: the standing list is read by
/// [`super::reports::tick`], and here each open week and open standing report.
pub(super) fn tick(st: &mut State) -> bool {
    let mut started = week::again(st);
    let open: Vec<String> = standings(st)
        .filter(|s| matches!(s.read, Read::Ready(_)))
        .map(|s| s.repo.clone())
        .collect();
    if let Some(origin) = st.kept() {
        for repo in open {
            started = true;
            read_standing(st, &origin, &repo);
        }
    }
    started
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
    let quiet = match &r.kind {
        Kind::Week(_) => "Weekly report".to_owned(),
        Kind::Standing(s) => format!("Standing report, {}", s.repo),
    };
    bar = bar.child(super::card::words(
        super::card::title(title, device, k).fit(k),
        super::card::quiet(quiet, device, k),
    ));
    let body = match &r.kind {
        Kind::Week(w) => week::view(w, k, device),
        Kind::Standing(s) => standing::view(s, k, device),
    };
    col()
        .key("report")
        .w_full()
        .h_full()
        .child(bar)
        .children(super::card::on(device).then(|| super::card::rule(device, k)))
        .child(super::card::follow(
            col()
                .key("report-body")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(col().w_full().max_w(MOST).pb(16.0).child(body)),
            device,
        ))
}

/// What a read that failed leaves.
fn failed(k: &Kit) -> El {
    note("Could not read it", k)
}

/// What the tests wait on: the report on top has its read.
#[cfg(test)]
pub(crate) fn settled(st: &State) -> bool {
    match st.top() {
        Screen::Report(r) => match &r.kind {
            Kind::Week(w) => !matches!(w.read, Read::Loading),
            Kind::Standing(s) => !matches!(s.read, Read::Loading),
        },
        _ => false,
    }
}

#[cfg(test)]
pub(crate) mod tests;
