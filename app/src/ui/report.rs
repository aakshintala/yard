//! A repo's standing report, open (console-api.md, "Reports"; `standing.rs`), and The week that
//! System's Reports tab draws (`week.rs`). On the Mac the standing report opens where a thread
//! does, beside System or over it on a window too narrow for both (`ui::open_thread`); on iPhone
//! it is pushed over the tab.

mod standing;
pub(super) mod week;

use rune::{El, ScrollSpec, col};
use rune_kit::{Button, ButtonVariant, Kit};

use super::settings::note;
use super::{Device, Screen, State};
use crate::client::reports;
use crate::ui::Fit as _;

/// A report is at most this wide (console-api.md, "Reports").
pub(super) const MOST: f32 = 760.0;

pub(crate) struct Report {
    pub(super) standing: standing::Standing,
}

pub(super) enum Read<T> {
    Loading,
    Ready(T),
    Failed,
}

/// Opens `repo`'s standing report, named `title` until it is read, and reads it whole.
pub(crate) fn open_standing(st: &mut State, repo: &str, title: &str) {
    let Some(origin) = st.kept() else { return };
    super::open_thread(
        st,
        Screen::Report(Report {
            standing: standing::Standing::new(repo, title),
        }),
    );
    read_standing(st, &origin, repo);
}

/// Reads `repo`'s report; a failed read leaves one already drawn.
fn read_standing(st: &mut State, origin: &str, repo: &str) {
    let request = week::fresh();
    for s in standings(st).filter(|s| s.repo == repo) {
        s.reading = true;
        s.request = request;
    }
    let (origin, repo) = (origin.to_owned(), repo.to_owned());
    super::run(
        st,
        move |f| (repo.clone(), reports::report(f, &origin, &repo)),
        move |st, (repo, answer), _| {
            for s in standings(st) {
                if s.repo == repo && s.request == request {
                    s.reading = false;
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
/// [`super::reports::tick`], and here The week and each open standing report.
pub(super) fn tick(st: &mut State) -> bool {
    let mut started =
        if !super::rail_covers(st) && matches!(super::layout::main_screen(st), Screen::System(_)) {
            week::again(st)
        } else {
            false
        };
    let open = match st.top() {
        Screen::Report(r) if !r.standing.reading => Some(r.standing.repo.clone()),
        _ => None,
    };
    if let (Some(origin), Some(repo)) = (st.kept(), open) {
        started = true;
        read_standing(st, &origin, &repo);
    }
    started
}

/// The open Reports tab's week.
fn weeks(st: &mut State) -> impl Iterator<Item = &mut week::Week> {
    st.screens.iter_mut().filter_map(|(_, s)| match s {
        Screen::System(s) => s.reports.as_mut().map(|r| &mut r.week),
        _ => None,
    })
}

/// Every open standing report.
fn standings(st: &mut State) -> impl Iterator<Item = &mut standing::Standing> {
    st.screens.iter_mut().filter_map(|(_, s)| match s {
        Screen::Report(r) => Some(&mut r.standing),
        _ => None,
    })
}

pub(crate) fn view(r: &Report, k: &Kit, back: bool, device: &Device) -> El {
    let title = r.standing.title().to_owned();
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
    bar = bar.child(super::card::words(
        super::card::title(title, device, k).fit(k),
        super::card::quiet(format!("Standing report, {}", r.standing.repo), device, k),
    ));
    let body = standing::view(&r.standing, k, device);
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
        Screen::Report(r) => !matches!(r.standing.read, Read::Loading),
        _ => false,
    }
}

#[cfg(test)]
pub(crate) mod tests;
