//! System's Reports tab and the standing reports it opens, against the console's fixtures
//! (`yard/console/fixtures/reports/`).

use std::sync::Arc;

use rune::Runtime;

use super::week;
use super::*;
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, MAC, PHONE, WIDE, compare, has, home_settled, kept, read, rect, runtime, texts, until,
};

mod late;
mod served;
mod sidebar;

/// System on its Reports tab at `size`, read.
pub(crate) fn list(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| super::super::home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| super::super::reports::open(st));
    // Until the tab's own reads and System's have ended, not a count of frames.
    until(&mut rt, |st| {
        super::super::reports::settled(st) && crate::ui::system_tests::settled(st)
    });
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

/// Whether the tab's week and an open standing report have been read.
fn report_read(st: &State) -> bool {
    super::super::reports::settled(st)
        && !st.screens.iter().any(
            |(_, s)| matches!(s, Screen::Report(r) if matches!(r.standing.read, Read::Loading)),
        )
}

/// Presses the row `key` and waits for the report it opens to be read.
pub(crate) fn open(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key} in {:?}", texts(rt));
    crate::ui_tests::tap(rt, key);
    until(rt, report_read);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

/// Scrolls the tab until `key` shows.
fn show(rt: &mut Runtime<State>, key: &str) {
    let target = key.to_owned();
    rt.update(move |_, tx| tx.scroll_into_view_in("system-list", &target));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

/// Presses the range `key` and waits for its week.
fn range(rt: &mut Runtime<State>, key: &str) {
    show(rt, key);
    crate::ui_tests::tap(rt, key);
    until(rt, report_read);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

/// The text of the element keyed `key`.
fn said(rt: &Runtime<State>, key: &str) -> String {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .and_then(|e| e.text)
        .unwrap_or_else(|| panic!("no text at {key}"))
}

fn label(rt: &Runtime<State>, key: &str) -> Option<String> {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .and_then(|e| e.label)
}

#[test]
fn the_tab_shows_each_standing_report_with_its_age_above_the_week() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, PHONE);
    for words in [
        "Standing",
        "Where yard stands",
        "Merges keep pace with filing, but parks per merge rose for a second week.",
        "20 minutes ago",
        "Fiber's health",
        "3 days ago",
        "The week",
        WEEK[0],
    ] {
        assert!(shows(&rt, words), "{words} in {:?}", texts(&rt));
    }
    assert!(!shows(&rt, "Weekly"), "the week is drawn, not a row to it");
    assert!(rect(&rt, "reports-example-fiber")[1] < rect(&rt, "week-sentences")[1]);
    assert_eq!(
        label(&rt, "reports-example-yard").as_deref(),
        Some("Where yard stands, 20 minutes ago")
    );
    // Fiber's report is good but three days old: its row carries the watch mark.
    let marks: Vec<String> = ["reports-example-yard", "reports-example-fiber"]
        .iter()
        .flat_map(|row| {
            let [x, y, w, h] = rect(&rt, row);
            crate::ui_tests::on_screen(&rt)
                .into_iter()
                .filter(|e| e.role == "img")
                .filter(|e| e.rect[0] >= x && e.rect[0] < x + w)
                .filter(|e| e.rect[1] >= y && e.rect[1] < y + h)
                .filter_map(|e| e.label)
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(
        marks,
        ["Watch", "Watch"],
        "yard's is at risk, Fiber's is old"
    );
    compare(&mut rt, "reports-phone");
}

#[test]
fn a_list_that_cannot_be_read_says_so_over_the_week() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/reports/standing", "not json");
    let rt = list(&fake, PHONE);
    assert!(shows(&rt, "Could not read it"), "{:?}", texts(&rt));
    assert!(shows(&rt, WEEK[0]), "the week still draws");
}

#[test]
fn a_standing_report_opens_pushed_on_iphone_whole() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, PHONE);
    open(&mut rt, "reports-example-yard");
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Report(_))));
    assert!(!has(&rt, "reports-list"), "pushed over the tab");
    assert_eq!(
        said(&rt, "report-byline"),
        "Written by Flywheel, 2 Dec 11:40"
    );
    for words in [
        "Where yard stands",
        "At risk",
        "Merges keep pace with filing, but parks per merge rose for a second week.",
        "Path",
        "Runs its own tickets: done in November",
        "Runs Fiber's tickets: two repos, one queue",
        "Now",
        "Findings",
        "One flaky test sends done tickets back for another round.",
        "26 checks",
        "1.9 parks a merge",
        "80%",
        "Nothing to change.",
        "Detail",
        "Parks by cause",
        "Builder questions lead, then failed jobs.",
        "Tickets in flight",
    ] {
        assert!(shows(&rt, words), "{words} in {:?}", texts(&rt));
    }
    // "Doing" is Markdown, its ticket a link.
    assert!(has(&rt, "finding-0-doing"));
    assert!(texts(&rt).iter().any(|t| t.contains("Quarantining it in")));
    compare(&mut rt, "report-standing-phone");
    crate::ui_tests::tap(&mut rt, "back");
    until(&mut rt, |st| matches!(st.top(), Screen::System(_)));
    rt.frame(1.0);
    assert!(has(&rt, "reports-list"), "back to the tab");
}

#[test]
fn a_finding_and_a_detail_row_open_and_fold() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, PHONE);
    open(&mut rt, "reports-example-yard");
    assert!(!has(&rt, "finding-0-body"));
    crate::ui_tests::tap(&mut rt, "finding-0");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "finding-0-body"));
    crate::ui_tests::tap(&mut rt, "finding-0");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "finding-0-body"));
    crate::ui_tests::tap(&mut rt, "report-detail-0");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "report-detail-0-body"));
    assert!(!has(&rt, "report-detail-1-body"));
}

#[test]
fn an_old_report_says_how_old_in_its_byline() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, PHONE);
    open(&mut rt, "reports-example-fiber");
    assert_eq!(
        said(&rt, "report-byline"),
        "Written by Surveyor, 29 Nov 09:00, written 3 days ago"
    );
    assert!(shows(&rt, "On track"));
    assert!(!shows(&rt, "Path"), "no path, none drawn");
    assert!(!shows(&rt, "Detail"));
}

#[test]
fn a_report_that_cannot_be_read_says_so() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/reports/standing?repo=example%2Fyard", "not json");
    let mut rt = list(&fake, PHONE);
    open(&mut rt, "reports-example-yard");
    assert!(shows(&rt, "Could not read it"), "{:?}", texts(&rt));
    assert!(shows(&rt, "Where yard stands"), "the row's title stands");
}

const WEEK: [&str; 4] = [
    "211 merged and 403 filed this week; the open list grew by 192.",
    "From filed to merged took 6 h 30 min at the median, and 2 days for one in ten.",
    "496 parks, 2.4 a merge; most from builder questions and failed jobs.",
    "$1254.61 spent; 3 jobs have no cost recorded.",
];

#[test]
fn the_week_shows_four_sentences_its_charts_and_findings() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/reports/standing", "[]");
    let mut rt = list(&fake, PHONE);
    for s in WEEK {
        assert!(shows(&rt, s), "{s} in {:?}", texts(&rt));
    }
    for (chart, legend) in [
        ("flow", &["Merged", "Filed"][..]),
        (
            "parks",
            &[
                "Builder questions",
                "Failed jobs",
                "Conflicts with main",
                "Stuck findings",
                "Other",
            ][..],
        ),
        ("spend", &[][..]),
    ] {
        assert!(has(&rt, &format!("chart-{chart}")));
        for words in legend {
            assert!(shows(&rt, words), "{words} in {chart}'s legend");
        }
        for day in 0..7 {
            assert!(has(&rt, &format!("{chart}-day-{day}")));
        }
    }
    assert!(!shows(&rt, "Spend, Spend"), "one series, no legend");
    assert_eq!(
        said(&rt, "chart-flow-box"),
        "This week: 211 merged, 403 filed"
    );
    assert_eq!(said(&rt, "chart-spend-box"), "This week: $1254.61 spent");
    // A value on each bar: the busiest day's.
    assert!(shows(&rt, "126") && shows(&rt, "$278"));
    assert_eq!(
        said(&rt, "week-findings"),
        "Implementation 141, test gap 12, disputed 6, spec gap 2"
    );
    // Each day is one element, read as its date and numbers.
    assert_eq!(
        label(&rt, "flow-day-0").as_deref(),
        Some("Thu 26 Nov: 2 merged, 7 filed")
    );
    assert_eq!(
        label(&rt, "parks-day-0").as_deref(),
        Some("Thu 26 Nov: 5 parks: builder questions 2, failed jobs 2, other 1")
    );
    assert_eq!(
        label(&rt, "spend-day-6").as_deref(),
        Some("Wed 2 Dec: $181.76 spent")
    );
    compare(&mut rt, "report-week-phone");
}

#[test]
fn each_range_reads_its_own_days_and_the_choice_is_not_kept() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, PHONE);
    range(&mut rt, "range-30d");
    assert!(
        texts(&rt)
            .iter()
            .any(|t| t.contains(" in the last 30 days; ")),
        "{:?}",
        texts(&rt)
    );
    assert!(has(&rt, "flow-day-29") && !has(&rt, "flow-day-30"));
    assert!(said(&rt, "chart-flow-box").starts_with("30 days: "));
    range(&mut rt, "range-90d");
    assert!(
        texts(&rt)
            .iter()
            .any(|t| t.contains(" in the last 90 days; "))
    );
    assert!(has(&rt, "flow-day-89"));
    // Another tab and back: the week opens on this week.
    crate::ui::system_tests::tab(&mut rt, "overview");
    crate::ui::system_tests::tab(&mut rt, "reports");
    until(&mut rt, report_read);
    rt.frame(1.0 / 60.0);
    assert!(shows(&rt, WEEK[0]), "{:?}", texts(&rt));
}

/// The centre of the element keyed `key`.
fn centre(rt: &Runtime<State>, key: &str) -> (f32, f32) {
    let [x, y, w, h] = rect(rt, key);
    (x + w / 2.0, y + h / 2.0)
}

#[test]
fn on_the_mac_a_day_hovered_shows_its_numbers() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, MAC);
    show(&mut rt, "chart-flow");
    let (x, y) = centre(&rt, "flow-day-0");
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(said(&rt, "chart-flow-box"), "Thu 26 Nov: 2 merged, 7 filed");
    assert_eq!(
        said(&rt, "chart-parks-box"),
        "This week: 496 parks: builder questions 159, failed jobs 124, conflicts with main 89, stuck findings 87, other 37"
    );
    let (x, y) = centre(&rt, "flow-day-2");
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        said(&rt, "chart-flow-box"),
        "Sat 28 Nov: 63 merged, 126 filed"
    );
    rt.pointer_move(2.0, 2.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        said(&rt, "chart-flow-box"),
        "This week: 211 merged, 403 filed"
    );
}

#[test]
fn on_iphone_a_day_held_shows_its_numbers_until_lifted() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, PHONE);
    show(&mut rt, "chart-flow");
    let (x, y) = centre(&rt, "flow-day-2");
    rt.pointer_down(x, y);
    rt.frame(0.6);
    assert_eq!(
        said(&rt, "chart-flow-box"),
        "Sat 28 Nov: 63 merged, 126 filed"
    );
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        said(&rt, "chart-flow-box"),
        "This week: 211 merged, 403 filed"
    );
}

#[test]
fn on_a_wide_mac_a_standing_report_opens_beside_the_tab() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, WIDE);
    open(&mut rt, "reports-example-yard");
    assert!(has(&rt, "reports-list") && has(&rt, "rail"));
    let [lx, _, lw, _] = rect(&rt, "reports-list");
    let [rx, ..] = rect(&rt, "report");
    assert!(rx >= lx + lw - 1.0, "the report is beside the tab");
    compare(&mut rt, "reports-wide");
    // Another report takes the open one's place.
    open(&mut rt, "reports-example-fiber");
    let reports = read(&mut rt, |st| {
        st.open().filter(|s| matches!(s, Screen::Report(_))).count()
    });
    assert_eq!(reports, 1);
    assert!(shows(&rt, "On track"));
}

#[test]
fn on_a_mac_too_narrow_for_both_the_report_covers_the_list() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, (900.0, 700.0));
    open(&mut rt, "reports-example-yard");
    let main = rect(&rt, "main");
    let report = rect(&rt, "report");
    assert!(
        (report[0] - main[0]).abs() < 1.0,
        "{report:?} over {main:?}"
    );
}

#[test]
fn the_sentences_and_names_read_as_the_page_does() {
    assert_eq!(week::date("2026-11-26"), "Thu 26 Nov");
    assert_eq!(week::date("2024-02-29"), "Thu 29 Feb");
    assert_eq!(week::date("2026-01-01"), "Thu 1 Jan");
    assert_eq!(week::date("soon"), "soon");
    assert_eq!(week::cause("head_moved"), "Head moved");
    assert_eq!(week::cause(""), "No cause");
}

#[test]
fn a_figure_keeps_the_precision_its_owner_gave() {
    let f = |value: f64| {
        super::standing::figure(&crate::client::reports::Figure {
            value,
            unit: String::new(),
            series: vec![],
        })
    };
    assert_eq!(f(0.04), "0.04");
    assert_eq!(f(1.26), "1.26");
    assert_eq!(f(1.9), "1.9");
    assert_eq!(f(26.0), "26");
}

#[test]
fn a_day_is_picked_by_where_the_finger_is_on_the_row() {
    assert_eq!(week::day_at(16.0, 390.0, 90), 0);
    assert_eq!(week::day_at(195.0, 390.0, 90), 45);
    assert_eq!(week::day_at(500.0, 390.0, 90), 89);
    assert_eq!(week::day_at(0.0, 390.0, 90), 0);
}

#[test]
fn on_iphone_a_day_of_ninety_can_be_held() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, PHONE);
    range(&mut rt, "range-90d");
    show(&mut rt, "chart-flow");
    let (x, y) = centre(&rt, "flow-day-45");
    rt.pointer_down(x, y);
    rt.frame(0.6);
    let want = label(&rt, "flow-day-45").unwrap();
    assert_eq!(said(&rt, "chart-flow-box"), want);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert!(said(&rt, "chart-flow-box").starts_with("90 days: "));
}

#[test]
fn a_read_that_lands_late_does_not_overwrite_a_newer_week() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, PHONE);
    rt.update(|st, _| {
        let old = super::weeks(st).map(|w| w.token).next().unwrap();
        // The owner left and came back: the open week now waits on a newer read.
        for w in super::weeks(st) {
            w.token = old + 1000;
            w.read = Read::Loading;
        }
        week::land(st, old, Err(crate::client::ReadError::NoAnswer));
    });
    let mut loading = false;
    rt.update(|st, _| loading = super::weeks(st).any(|w| matches!(w.read, Read::Loading)));
    assert!(loading, "an old read's answer lands nowhere");
}

#[test]
fn a_failed_week_recovers_on_the_schedule() {
    for selected in [false, true] {
        let fake = Arc::new(Fake::console());
        let path = if selected {
            "/api/reports?range=30d"
        } else {
            "/api/reports?range=week"
        };
        fake.fail_reads(path, Some(503));
        let mut rt = list(&fake, PHONE);
        if selected {
            range(&mut rt, "range-30d");
        }
        assert!(shows(&rt, "Could not read it"));
        let before = fake
            .asked()
            .iter()
            .filter(|url| url.ends_with(path))
            .count();
        fake.fail_reads(path, None);
        rt.frame(5.0);
        assert_eq!(
            fake.asked()
                .iter()
                .filter(|url| url.ends_with(path))
                .count(),
            before,
            "a failure does not cause a rapid retry"
        );
        rt.frame(6.0);
        until(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| matches!(s, Screen::System(s) if s.reports.as_ref().is_some_and(|r| matches!(r.week.read, Read::Ready(_)))))
        });
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "week-sentences"), "{:?}", texts(&rt));
        rt.update(|st, _| super::super::sheet::open(st, "flywheel"));
        until(&mut rt, |st| matches!(st.top(), Screen::Sheet(_)));
        let before = fake
            .asked()
            .iter()
            .filter(|url| url.ends_with(path))
            .count();
        rt.frame(11.0);
        let after = fake
            .asked()
            .iter()
            .filter(|url| url.ends_with(path))
            .count();
        assert_eq!(after, before, "a covered report must not refresh");
    }
}

#[test]
fn a_failed_standing_report_recovers_on_the_schedule() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, PHONE);
    let path = "/api/reports/standing?repo=example%2Fyard";
    fake.fail_reads(path, Some(503));
    open(&mut rt, "reports-example-yard");
    assert!(shows(&rt, "Could not read it"), "{:?}", texts(&rt));
    let before = fake
        .asked()
        .iter()
        .filter(|url| url.ends_with(path))
        .count();
    assert_eq!(before, 1, "the initial report request failed");
    fake.fail_reads(path, None);
    rt.frame(11.0);
    rt.frame(11.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let after = fake
        .asked()
        .iter()
        .filter(|url| url.ends_with(path))
        .count();
    assert!(
        after > before,
        "the visible failed report was not retried: {before} before, {after} after"
    );
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Report(r) if matches!(r.standing.read, Read::Ready(_))),
    );
    rt.frame(1.0 / 60.0);
    assert!(shows(&rt, "At risk"), "{:?}", texts(&rt));
}

#[test]
fn the_list_and_an_open_report_are_read_again_on_the_schedule() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, WIDE);
    open(&mut rt, "reports-example-yard");
    fake.serve(
        "/api/reports/standing",
        r#"[{"repo": "example/yard", "title": "Where yard stands, again", "by": "flywheel", "at": 1796211600000, "state": "good", "line": "Newly written."}]"#,
    );
    rt.frame(11.0);
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| {
            matches!(s, Screen::System(s) if s.reports.as_ref().is_some_and(|r| {
                matches!(&r.list, super::super::reports::List::Ready(l) if l.iter().any(|l| l.line == "Newly written."))
            }))
        })
    });
    rt.frame(1.0 / 60.0);
    assert!(shows(&rt, "Newly written."), "{:?}", texts(&rt));
}

#[test]
fn choosing_another_place_closes_the_open_report() {
    let fake = Arc::new(Fake::console());
    for size in [WIDE, MAC] {
        let mut rt = list(&fake, size);
        open(&mut rt, "reports-example-yard");
        crate::ui_tests::tap(&mut rt, "channel-general");
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            read(&mut rt, |st| matches!(st.top(), Screen::Channel(_))),
            "{size:?}"
        );
        assert!(
            read(&mut rt, |st| !st
                .screens
                .iter()
                .any(|(_, s)| matches!(s, Screen::Report(_)))),
            "{size:?}: no report is left on the stack"
        );
        assert!(!has(&rt, "rail"), "{size:?}");
    }
}

/// The texts keyed as a value of `chart`'s days, as (day, series, text).
fn values_of(rt: &Runtime<State>, chart: &str) -> Vec<(usize, usize, String)> {
    let mut out: Vec<_> = crate::ui_tests::on_screen(rt)
        .into_iter()
        .filter_map(|e| {
            let rest = e
                .key
                .as_deref()?
                .strip_prefix(chart)?
                .strip_prefix("-value-")?
                .to_owned();
            let (d, j) = rest.split_once('-')?;
            Some((d.parse().ok()?, j.parse().ok()?, e.text?))
        })
        .collect();
    out.sort();
    out
}

#[test]
fn thirty_and_ninety_days_label_the_highest_bar_and_the_latest_day_only() {
    let fake = Arc::new(Fake::console());
    for (range, flow, parks, spend) in [
        (
            "range-30d",
            vec![(12, 1, "57"), (29, 0, "13"), (29, 1, "35")],
            vec![(9, 0, "56"), (29, 0, "26")],
            vec![(6, 0, "$264"), (29, 0, "$154")],
        ),
        (
            "range-90d",
            vec![(22, 1, "58"), (89, 0, "37"), (89, 1, "32")],
            vec![(10, 0, "64"), (89, 0, "43")],
            vec![(33, 0, "$279"), (89, 0, "$74")],
        ),
    ] {
        let mut rt = list(&fake, PHONE);
        self::range(&mut rt, range);
        for (chart, want) in [("flow", flow), ("parks", parks), ("spend", spend)] {
            let want: Vec<_> = want
                .into_iter()
                .map(|(d, j, t)| (d, j, t.to_owned()))
                .collect();
            assert_eq!(values_of(&rt, chart), want, "{chart} at {range}");
        }
    }
}

#[test]
fn this_week_at_the_largest_iphone_text_size_keeps_all_seven_values() {
    let fake = Arc::new(Fake::console());
    for scale in [1.0, 23.0 / 17.0, 3.0] {
        let mut rt = list(&fake, PHONE);
        rt.set_system_text_scale(scale);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        for chart in ["parks", "spend"] {
            let v = values_of(&rt, chart);
            assert_eq!(
                v.iter().map(|(d, _, _)| *d).collect::<Vec<_>>(),
                (0..7).collect::<Vec<_>>(),
                "{chart} at {scale}: {v:?}"
            );
            assert!(v.iter().all(|(_, _, t)| !t.is_empty()));
        }
        assert_eq!(values_of(&rt, "flow").len(), 14, "flow at {scale}");
        assert!(values_of(&rt, "spend").iter().any(|(_, _, t)| t == "$278"));
    }
}

/// Every value of `chart` sits over its own bar and inside the chart: the label's span holds the
/// centre of the bar it says, and lies within the row of days.
fn assert_over_own_bars(
    rt: &Runtime<State>,
    chart: &str,
    days: usize,
    across: usize,
    above: bool,
    at: &str,
) {
    let first = rect(rt, &format!("{chart}-day-0"));
    let last = rect(rt, &format!("{chart}-day-{}", days - 1));
    let (left, right) = (first[0], last[0] + last[2]);
    let values = values_of(rt, chart);
    assert!(!values.is_empty(), "{chart} {at}");
    for (d, j, _) in values {
        let day = rect(rt, &format!("{chart}-day-{d}"));
        let label = rect(rt, &format!("{chart}-value-{d}-{j}"));
        let bar = day[0] + day[2] * (j as f32 + 0.5) / across as f32;
        assert!(
            label[0] - 2.0 <= bar && bar <= label[0] + label[2] + 2.0,
            "{chart} day {d} series {j} {at}: label {label:?} not over its bar at {bar}"
        );
        // Centred on its own bar, unless that would pass the chart's edge: then flush with it.
        let off = (label[0] + label[2] / 2.0 - bar).abs();
        let flush = (label[0] - left).abs() <= 1.0 || (label[0] + label[2] - right).abs() <= 1.0;
        assert!(
            off <= 2.0 || flush,
            "{chart} day {d} series {j} {at}: label {label:?} off its bar {bar} by {off}"
        );
        if above {
            // On a line of its own over the bars, not squeezed inside the narrow bar.
            assert!(
                label[1] + label[3] <= day[1] + 1.0,
                "{chart} day {d} {at}: {label:?} in the bars {day:?}"
            );
        } else {
            // On its day's bars as the 560-point card lays it out: the label's foot sits on the
            // top of the bars, which are the day's unkeyed boxes below the one that holds label
            // and bars together. A label under the bars, or over them, is off by their height.
            let day_foot = day[1] + day[3];
            let mut tops: Vec<f32> = rt
                .elements()
                .into_iter()
                .filter(|e| !e.exiting && e.text.is_none() && e.key.is_none())
                .map(|e| e.rect)
                .filter(|r| r[0] >= day[0] - 0.5 && r[0] + r[2] <= day[0] + day[2] + 0.5)
                .filter(|r| (r[1] + r[3] - day_foot).abs() <= 0.5)
                .map(|r| r[1])
                .collect();
            tops.sort_by(f32::total_cmp);
            tops.dedup_by(|a, b| (*a - *b).abs() <= 0.5);
            let bars = *tops
                .get(1)
                .unwrap_or_else(|| panic!("{chart} day {d} {at}: no bars in {day:?}"));
            let foot = label[1] + label[3];
            assert!(
                (foot - bars).abs() <= 1.0,
                "{chart} day {d} series {j} {at}: label {label:?} not on the bars' top {bars}"
            );
        }
        assert!(
            label[0] >= left - 1.0 && label[0] + label[2] <= right + 1.0,
            "{chart} day {d} {at}: label {label:?} outside {left}..{right}"
        );
    }
}

#[test]
fn this_weeks_values_sit_over_their_own_bars_at_text_sizes_1_and_1_5() {
    let fake = Arc::new(Fake::console());
    for size in [PHONE, WIDE] {
        for scale in [1.0, 1.5] {
            let mut rt = list(&fake, size);
            rt.set_system_text_scale(scale);
            for _ in 0..30 {
                rt.frame(1.0 / 60.0);
            }
            let at = format!("at {size:?}, text {scale}");
            // A flow value, two bars to a day, fits inside its bar at 1.0 and none does at 1.5 on
            // the phone; the Mac's thread card is 560 wide (D-735-1), wide enough for it at 1.5.
            let above = scale > 1.0 && size == PHONE;
            assert_over_own_bars(&rt, "flow", 7, 2, above, &at);
            assert_over_own_bars(&rt, "parks", 7, 1, false, &at);
            assert_over_own_bars(&rt, "spend", 7, 1, false, &at);
        }
    }
}

#[test]
fn the_latest_days_value_sits_over_its_bar_at_text_sizes_1_and_1_5() {
    let fake = Arc::new(Fake::console());
    for size in [PHONE, WIDE] {
        for scale in [1.0, 1.5] {
            for (range, n) in [("range-30d", 30), ("range-90d", 90)] {
                let mut rt = list(&fake, size);
                self::range(&mut rt, range);
                rt.set_system_text_scale(scale);
                for _ in 0..30 {
                    rt.frame(1.0 / 60.0);
                }
                let at = format!("at {range}, {size:?}, text {scale}");
                assert!(
                    values_of(&rt, "flow").iter().any(|(d, _, _)| *d == n - 1),
                    "{at}"
                );
                assert_over_own_bars(&rt, "flow", n, 2, true, &at);
                assert_over_own_bars(&rt, "parks", n, 1, true, &at);
                assert_over_own_bars(&rt, "spend", n, 1, true, &at);
                // The latest day's label ends at the chart's end, not inward by half its width.
                let last = rect(&rt, &format!("spend-day-{}", n - 1));
                let label = rect(&rt, &format!("spend-value-{}-0", n - 1));
                assert!(
                    (label[0] + label[2] - (last[0] + last[2])).abs() <= 1.0
                        || (label[0] + label[2] / 2.0 - (last[0] + last[2] / 2.0)).abs() <= 2.0,
                    "{at}: {label:?} {last:?}"
                );
            }
        }
    }
}

#[test]
fn a_pane_wider_than_the_report_body_measures_the_body() {
    let mut device = crate::ui::Device::this();
    device.pane = [1400.0, 900.0];
    let wide = super::week::row_width(&device);
    device.pane = [760.0, 900.0];
    assert_eq!(wide, super::week::row_width(&device));
    assert_eq!(wide, 760.0 - 32.0);
}

#[test]
fn this_weeks_values_sit_over_their_bars_in_a_pane_wider_than_the_body() {
    let fake = Arc::new(Fake::console());
    for scale in [1.0, 1.5] {
        let mut rt = list(&fake, (1700.0, 900.0));
        rt.set_system_text_scale(scale);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let at = format!("at 1700 wide, text {scale}");
        // The card is 560 wide, so a flow value fits inside its bar at 1.5 too.
        assert_over_own_bars(&rt, "flow", 7, 2, false, &at);
        assert_over_own_bars(&rt, "parks", 7, 1, false, &at);
    }
}

/// The texts of the card `card` drawn between its top and `rule` at `size`.
fn header_texts(rt: &Runtime<State>, card: &str, rule: &str, size: f32) -> Vec<String> {
    // 17 is the title; 0 is the quiet line, which is smaller and not the controls' 10.
    let is = |s: f32| {
        if size == 0.0 {
            (11.0..17.0).contains(&s)
        } else {
            s == size
        }
    };
    let find = |key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap_or_else(|| panic!("no {key}"))
            .rect
    };
    let (card, rule) = (find(card), find(rule));
    assert_eq!(
        rule[1] - card[1],
        crate::ui::card::HEAD,
        "the header is 52 tall"
    );
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting && e.rect[1] >= card[1] && e.rect[1] < rule[1])
        .filter(|e| e.rect[0] >= card[0] && e.rect[0] < card[0] + card[2])
        .filter(|e| e.text_style.as_ref().is_some_and(|s| is(s.size)))
        .filter_map(|e| e.text)
        .collect()
}

fn line(rt: &Runtime<State>, key: &str) -> f32 {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .map(|e| e.opacity)
        .unwrap_or_else(|| panic!("no {key}"))
}

fn wheel(rt: &mut Runtime<State>, card: &str, dy: f32) {
    let [x, y, w, h] = rect(rt, card);
    rt.wheel(x + w / 2.0, y + h / 2.0, dy);
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
}

/// console-api.md, "A card": from 900 points an open report is a card whose header is 52 tall
/// with the title at 17 and a quiet line after it (t-1016).
#[test]
fn from_900_points_a_standing_report_is_a_card_with_a_title_and_a_quiet_line() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, WIDE);
    open(&mut rt, "reports-example-yard");
    assert_eq!(
        header_texts(&rt, "side-card", "side-rule", 17.0),
        ["Where yard stands"]
    );
    assert!(
        header_texts(&rt, "side-card", "side-rule", 0.0)
            .iter()
            .any(|t| t == "Standing report, example/yard")
    );
}

/// The header's line shows only while the open report is scrolled.
#[test]
fn the_report_header_shows_its_line_only_while_scrolled() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, (1200.0, 420.0));
    show(&mut rt, "reports-example-yard");
    open(&mut rt, "reports-example-yard");
    wheel(&mut rt, "side-card", 5000.0);
    assert_eq!(line(&rt, "side-rule"), 0.0, "the report at its top");
    wheel(&mut rt, "side-card", -60.0);
    assert_eq!(line(&rt, "side-rule"), 1.0, "the report scrolled");
    wheel(&mut rt, "side-card", 5000.0);
    assert_eq!(line(&rt, "side-rule"), 0.0, "the report back at its top");
}

/// The tab alone, as the owner sees it on each device in each mode (iPhone light is
/// `reports-phone`).
#[test]
fn the_tab_draws_on_the_mac_and_on_iphone_in_the_dark() {
    let fake = Arc::new(Fake::console());
    for (name, size, dark) in [
        ("reports-phone-dark", PHONE, true),
        ("reports-mac", MAC, false),
        ("reports-mac-dark", MAC, true),
    ] {
        let mut rt = list(&fake, size);
        rt.set_system_dark(dark);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        compare(&mut rt, name);
    }
}
