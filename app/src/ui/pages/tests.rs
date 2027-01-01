//! Pages on the fake console: when it reads, and what a read leaves of what the reader did.

use std::sync::Arc;

use rune::Runtime;
use serde_json::json;

use super::settled;
use crate::fixtures::Fake;
use crate::ui::{State, home};
use crate::ui_tests::*;

const COST: &str = "/api/pages/cost";
/// The console's time in its fixtures' answers.
const FILLED: i64 = 1_796_213_400_000;

/// The page `cost`: a table of 200 runs whose figures all rise by `extra`.
fn cost(extra: u64, change: impl FnOnce(&mut serde_json::Value)) -> String {
    let rows: Vec<_> = (0..200)
        .map(|i| json!([format!("run-{i}"), i + extra]))
        .collect();
    let mut live = json!({
        "name": "cost", "role": "flywheel", "revision": 1, "created_at": 1, "updated_at": 1,
        "role_configured": true, "filling": false, "refresh_secs": 60, "failure": null,
        "failures": {},
        "page": {"v": 1, "title": "Spend", "filled_at": FILLED, "errors": {}, "parts": [
            {"type": "text", "text": "At list price."},
            {"type": "table", "id": "runs", "search": true, "columns": [
                {"id": "run", "title": "Run"},
                {"id": "n", "title": "Spent", "kind": "number"},
            ], "rows": rows},
            {"type": "code", "text": "line\n".repeat(80)},
        ]},
    });
    change(&mut live);
    live.to_string()
}

fn home_on(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

/// Presses the Pages row, which the left column may hold below its fold.
fn press_pages(rt: &mut Runtime<State>) {
    rt.update(|_, tx| tx.scroll_into_view_in("home-list", "home-pages"));
    rt.frame(1.0 / 60.0);
    click(rt, "home-pages");
}

fn opened(fake: &Arc<Fake>) -> Runtime<State> {
    let mut rt = home_on(fake, MAC);
    press_pages(&mut rt);
    until(&mut rt, settled);
    click(&mut rt, "pages-open-cost");
    until(&mut rt, settled);
    rt
}

fn asked(fake: &Fake, path: &str) -> usize {
    fake.asked().iter().filter(|u| u.ends_with(path)).count()
}

fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t.contains(words))
}

/// The next read due, landed.
fn a_minute_on(rt: &mut Runtime<State>) {
    rt.frame(61.0);
    until(rt, settled);
}

/// Losing the reader's place each minute makes a live page unreadable; a failure that hides its
/// age passes old figures off as new ones.
#[test]
fn new_figures_keep_the_search_and_scroll_and_a_failure_keeps_the_old_ones_with_their_time() {
    let fake = Arc::new(Fake::console());
    fake.serve(COST, cost(0, |_| ()));
    let mut rt = opened(&fake);
    assert!(shows(&rt, "Flywheel · Figures from"), "{:?}", texts(&rt));
    click(&mut rt, "page.1.search");
    press(&mut rt, rune::Key::Text("run-19".into()));
    assert!(shows(&rt, "run-199") && !shows(&rt, "run-20"));
    let [x, y, w, h] = rect(&rt, "pages-scroll-cost");
    rt.wheel(x + w / 2.0, y + h - 10.0, -120.0);
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    let before = rect(&rt, "page.1.search");
    assert!(before[1] < y, "the page scrolled: {before:?}");

    fake.serve(COST, cost(5000, |_| ()));
    a_minute_on(&mut rt);
    assert!(
        shows(&rt, "5,199") && !shows(&rt, "run-20"),
        "{:?}",
        texts(&rt)
    );
    assert_eq!(rect(&rt, "page.1.search"), before);

    fake.serve(
        COST,
        cost(5000, |live| {
            live["failures"] = json!({"parts[1]": {"error": "too slow", "figures_at": FILLED}});
        }),
    );
    a_minute_on(&mut rt);
    assert!(shows(&rt, "5,199"));
    assert!(
        shows(&rt, "Not refreshed: too slow. These figures are from"),
        "{:?}",
        texts(&rt)
    );

    fake.serve(
        COST,
        cost(0, |live| {
            live["role_configured"] = false.into();
            live["page"] = serde_json::Value::Null;
        }),
    );
    a_minute_on(&mut rt);
    assert!(shows(&rt, "no longer a role here") && !shows(&rt, "5,199"));
}

/// A hold the minute's read drops makes the reader press again; one kept past its value shows none.
#[test]
fn a_pressed_bar_filters_the_page_until_a_read_leaves_its_value_out() {
    let fake = Arc::new(Fake::console());
    let serve = |rows: serde_json::Value| {
        let change = |live: &mut serde_json::Value| {
            live["page"]["data"] = json!({"runs": {"columns": ["day", "usd"], "rows": rows}});
            live["page"]["parts"] = json!([
                {"type": "bar_chart", "id": "days", "label": "By day", "of": "runs", "by": "day",
                    "sum": "usd"},
                {"type": "stats", "items": [
                    {"label": "Spent", "value": {"of": "runs", "sum": "usd"}}]},
            ]);
        };
        fake.serve(COST, cost(0, change));
    };
    serve(json!([["Wed", 100], ["Thu", 20], ["Thu", 3]]));
    let mut rt = opened(&fake);
    assert!(shows(&rt, "123"), "{:?}", texts(&rt));
    click(&mut rt, "page.0.mark.1");
    assert!(hold_chips(&rt.elements()) == ["Thu"] && !shows(&rt, "123"));

    serve(json!([["Wed", 100], ["Thu", 20], ["Thu", 4]]));
    a_minute_on(&mut rt);
    // Its bar, and the stat.
    let all = texts(&rt);
    assert_eq!(all.iter().filter(|t| *t == "24").count(), 2, "{all:?}");
    assert!(hold_chips(&rt.elements()) == ["Thu"] && !shows(&rt, "124"));

    serve(json!([["Wed", 100], ["Fri", 50]]));
    a_minute_on(&mut rt);
    assert!(hold_chips(&rt.elements()).is_empty() && shows(&rt, "150"));
}

/// `yardd` runs a page's queries when it is read, so a page nobody looks at must not be read.
#[test]
fn a_page_is_read_each_minute_while_shown_and_never_once_left() {
    let fake = Arc::new(Fake::console());
    fake.serve(COST, cost(0, |_| ()));
    let mut rt = opened(&fake);
    assert_eq!(asked(&fake, COST), 1);
    rt.frame(30.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(asked(&fake, COST), 1);
    a_minute_on(&mut rt);
    assert_eq!(asked(&fake, COST), 2);
    click(&mut rt, "pages-reload");
    until(&mut rt, settled);
    assert_eq!(asked(&fake, COST), 3);

    click(&mut rt, "home-tickets");
    for _ in 0..3 {
        rt.frame(61.0);
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(asked(&fake, COST), 3);
}

/// Pages is the owner's to turn off on every device.
#[test]
fn pages_is_not_offered_or_read_when_off() {
    let off = Arc::new(Fake::console());
    let nav = include_str!("../../../../yard/console/fixtures/nav.json");
    let mut nav: serde_json::Value = serde_json::from_str(nav).unwrap();
    nav["pages"] = false.into();
    off.serve("/api/nav", nav.to_string());
    for size in [MAC, PHONE] {
        let mut rt = home_on(&off, size);
        assert!(has(&rt, "home-tickets") && !has(&rt, "home-pages"));
        rt.update(|st, _| super::open(st));
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "pages-off"));
        assert_eq!(asked(&off, "/api/pages"), 0);
    }
}

/// Figures left on screen after the owner turned Pages off break the off setting, a diagram
/// shown full screen over the page too; so does a read, which can start the page's queries.
#[test]
fn turning_pages_off_closes_an_open_diagram_and_stops_reads_until_it_is_on() {
    let fake = Arc::new(Fake::console());
    let graph = json!({"type": "graph", "id": "g",
        "nodes": [{"id": "a", "title": "Build"}, {"id": "b", "title": "Merge"}],
        "edges": [{"from": "a", "to": "b"}]});
    fake.serve(COST, cost(0, |live| live["page"]["parts"] = json!([graph])));
    let mut rt = opened(&fake);
    rt.click_by_role("button", "Open the diagram full screen");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "diagram.full"));

    let nav = include_str!("../../../../yard/console/fixtures/nav.json");
    let mut nav: serde_json::Value = serde_json::from_str(nav).unwrap();
    let on = nav.to_string();
    nav["pages"] = false.into();
    fake.serve("/api/nav", nav.to_string());
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, |st| home::nav_now(st).is_some_and(|n| !n.pages));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "pages-off"));
    assert!(!has(&rt, "diagram.full"));

    let before = asked(&fake, COST);
    for _ in 0..3 {
        a_minute_on(&mut rt);
    }
    rt.update(|st, _| super::again(st));
    a_minute_on(&mut rt);
    assert_eq!(asked(&fake, COST), before);

    fake.serve("/api/nav", on);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, |st| home::nav_now(st).is_some_and(|n| n.pages));
    a_minute_on(&mut rt);
    assert!(asked(&fake, COST) > before);
    assert!(has(&rt, "pages-scroll-cost"));
}

#[test]
fn phone_offers_pages_and_reads_the_open_page() {
    for dark in [false, true] {
        let fake = Arc::new(Fake::console());
        fake.serve(COST, cost(0, |_| ()));
        let mut rt = home_on(&fake, PHONE);
        rt.set_system_dark(dark);
        assert!(has(&rt, "home-pages"));
        press_pages(&mut rt);
        until(&mut rt, settled);
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "pages-open-cost"));
        let shade = if dark { "dark" } else { "light" };
        if let Some(dir) = crate::shots::dir() {
            crate::shots::write(&mut rt, &dir, &format!("phone-pages-list-{shade}"));
        }
        click(&mut rt, "pages-open-cost");
        until(&mut rt, settled);
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "pages-scroll-cost"));
        assert!(shows(&rt, "At list price."));
        assert_eq!(asked(&fake, COST), 1);
        if let Some(dir) = crate::shots::dir() {
            crate::shots::write(&mut rt, &dir, &format!("phone-pages-open-{shade}"));
        }
        assert!(has(&rt, "back"));
        click(&mut rt, "pages-all");
        until(&mut rt, settled);
        assert!(has(&rt, "pages-open-cost"));
    }
}

#[test]
fn the_list_and_an_open_page_are_drawn() {
    let fake = Arc::new(Fake::console());
    let mut rt = home_on(&fake, MAC);
    press_pages(&mut rt);
    until(&mut rt, settled);
    compare(&mut rt, "pages");
    click(&mut rt, "pages-open-cost");
    until(&mut rt, settled);
    assert_eq!(
        rt.elements()
            .iter()
            .filter(|e| e.text.as_deref() == Some("Tickets now"))
            .count(),
        1
    );
    compare(&mut rt, "pages-open");
}
