//! A page's check and its parts, drawn with no window.

use std::path::Path;

use rune::{App, AppSpec, ElementInfo, Env, Runtime, ScrollSpec, col};

use super::PageView;
use crate::client::page::check;
use crate::ui_tests::{MAC, PHONE};

/// Every basic part as filling leaves it, two of them with their query's error.
const FILLED: &str = r#"{"v":1,"title":"Spending","note":"List price","queries":{"cost":"SELECT 1"},
"filled_at":1796212800000,"errors":{"cost":"no such table"},"parts":[
{"type":"heading","text":"This week"},
{"type":"text","text":"A long line of plain text that has to wrap on a narrow phone rather than run off its side, and then some more of it."},
{"type":"note","text":"Three runs recorded no cost."},
{"type":"markdown","text":"**Bold** and [a link](https://example.com/a/very/long/address/that/goes/on/and/on/and/on/without/a/break)"},
{"type":"code","lang":"rust","text":"fn a_very_long_line() { let text = \"``` three backticks and far more than any phone is wide ```\"; }"},
{"type":"fold","id":"more","title":"Details","open":null,"parts":[{"type":"text","text":"Inside the fold"}]},
{"type":"stats","items":[{"label":"Spent","value":12.5,"hint":"list price","format":"money"},{"label":"Share","value":40,"hint":null,"format":"percent"},{"label":"Took","value":185000,"hint":null,"format":"duration"},{"label":"Last","value":1796212800000,"hint":null,"format":"time"},{"label":"Model","value":"opus","hint":null,"format":null}]},
{"type":"stats","error":"query returned no rows"},
{"type":"bar_chart","id":"by-model","label":"By model","horizontal":null,"bars":[{"name":"opus","value":8},{"name":"grok","value":4.5}],"format":"money"},
{"type":"bar_chart","id":"none","label":"Nothing yet","bars":[]},
{"type":"line_chart","id":"by-day","label":"By day","labels":["Mon","Tue"],"series":[{"name":"runs","values":[3,5]}],"format":null},
{"type":"line_chart","id":"broken","label":"Broken chart","error":"missing column n"},
{"type":"diff","id":"change","path":"src/lib.rs","old":"let a = 1;\n","new":"let a = 2; // a very long comment that no phone could ever show on one line of its own\n"},
{"type":"timeline","items":[{"when":"Monday","title":"Started","parts":[{"type":"text","text":"By the owner"}]}]},
{"type":"table","id":"runs","columns":[{"id":"n","title":"Runs"}],"rows":[[1]]}
]}"#;

struct Shown {
    page: PageView,
    dark: bool,
}

fn drawn(page: &str, size: (f32, f32), dark: bool) -> Runtime<Shown> {
    let page = check(page.as_bytes()).unwrap();
    let spec = AppSpec::<Shown>::new(
        "Page",
        size,
        || unreachable!("the page is given to `init`"),
        |s, cx| {
            let k = crate::ui::theme::kit(s.dark);
            let body = PageView::view(
                s,
                |s| &s.page,
                |s| &mut s.page,
                &k,
                cx.window_size().0,
                |ms| rune::LocalTime::at_offset(ms, 0),
            );
            let scroll = col()
                .w_full()
                .h_full()
                .scroll(ScrollSpec::default())
                .key("scroll");
            rune_kit::root(scroll.child(body), Vec::new())
        },
    );
    let app = App::new(spec).init(move || Shown {
        page: PageView::new(page),
        dark,
    });
    rune::text::set_system_fonts(false);
    let mut rt = app.headless_runtime(size, Env::new(false, 2.0));
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<Shown>) {
    for _ in 0..60 {
        if !rt.frame(1.0 / 60.0) && rt.wake_deadline().is_none() {
            break;
        }
    }
}

fn texts(rt: &Runtime<Shown>) -> String {
    let all: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    all.join("\n")
}

/// What runs past a side of the window, outside anything that scrolls sideways.
fn overflowing(rt: &Runtime<Shown>) -> Vec<String> {
    let els: Vec<ElementInfo> = rt.elements();
    let width = rt.viewport().0;
    let sideways = |i: usize| {
        std::iter::successors(els[i].parent, |&p| els[p].parent).any(|p| els[p].scroll_axes[0])
    };
    (0..els.len())
        .filter(|&i| !sideways(i) && !els[i].virtual_extent && els[i].rect[2] > 0.0)
        .filter(|&i| {
            let e = &els[i];
            let spills = e.text_size.is_some_and(|t| {
                !e.wrap && !e.truncate && t[0] > e.rect[2] - e.inset[0] - e.inset[2] + 0.5
            });
            spills || e.rect[0] < -0.5 || e.rect[0] + e.rect[2] > width + 0.5
        })
        .map(|i| format!("{:?} {:?} {:?}", els[i].path, els[i].text, els[i].rect))
        .collect()
}

#[test]
fn every_part_draws_at_both_sizes_and_themes_with_errors_in_their_places() {
    let good = Path::new(env!("CARGO_MANIFEST_DIR")).join("../yard/tests/pages/good");
    let mut pages: Vec<String> = std::fs::read_dir(good)
        .unwrap()
        .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
        .collect();
    pages.push(FILLED.into());
    for size in [PHONE, MAC] {
        for dark in [false, true] {
            for page in &pages {
                let rt = drawn(page, size, dark);
                assert_eq!(overflowing(&rt), Vec::<String>::new(), "{size:?} {page}");
            }
            let seen = texts(&drawn(FILLED, size, dark));
            for expected in [
                "Spending",
                "This week",
                "Three runs recorded no cost.",
                "Details",
                "$12.50",
                "40%",
                "3 min 5 s",
                "2 Dec 12:00",
                "opus",
                "query returned no rows",
                "By model",
                "No figures",
                "Broken chart",
                "missing column n",
                "Started",
                "By the owner",
                "Tables aren't drawn yet",
                // Markdown, code and both sides of the diff.
                "Bold",
                "fn a_very_long_line",
                "let a = 1;",
                "let a = 2;",
            ] {
                assert!(
                    seen.contains(expected),
                    "{size:?}: no {expected:?} in\n{seen}"
                );
            }
            assert!(!seen.contains("Inside the fold"));
            // The line chart's points, as each band of it is read out.
            let read: Vec<String> = drawn(FILLED, size, dark)
                .elements()
                .into_iter()
                .filter_map(|e| e.label)
                .collect();
            for point in ["Mon: runs 3", "Tue: runs 5"] {
                assert!(read.iter().any(|l| l == point), "{size:?}: {read:?}");
            }
        }
    }
}

#[test]
fn a_fold_opens_when_pressed() {
    let mut rt = drawn(FILLED, PHONE, false);
    rt.click_by_role("button", "Details");
    settle(&mut rt);
    assert!(texts(&rt).contains("Inside the fold"));
}

#[test]
fn bars_lie_flat_only_under_500_points() {
    let page = r#"{"v":1,"title":"T","parts":[{"type":"bar_chart","id":"a","bars":[{"name":"first","value":1},{"name":"second","value":2}]}]}"#;
    let tops = |size| {
        let rt = drawn(page, size, false);
        let top = |name: &str| {
            let of = |e: &ElementInfo| e.text.as_deref() == Some(name);
            rt.elements().into_iter().find(of).unwrap().rect[1]
        };
        (top("first"), top("second"))
    };
    let (first, second) = tops(PHONE);
    assert!(second > first, "one bar under the other");
    let (first, second) = tops(MAC);
    assert_eq!(first, second, "bars side by side");
}

#[test]
fn a_chart_writes_each_time_exactly_or_says_it_cannot() {
    let chart = |bars: &str| {
        let page = format!(
            r#"{{"v":1,"title":"T","filled_at":1,"parts":[{{"type":"bar_chart","id":"a","horizontal":true,"format":"time","bars":[{bars}]}}]}}"#
        );
        texts(&drawn(&page, MAC, false))
    };
    // As an `f32` this noon reads 11:59.
    let seen = chart(r#"{"name":"noon","value":1796212800000}"#);
    assert!(seen.contains("2 Dec 12:00"), "{seen}");
    let seen = chart(r#"{"name":"a","value":1796212860000},{"name":"b","value":1796212920000}"#);
    assert!(seen.contains("too close together to chart"), "{seen}");
}

#[test]
fn invalid_pages_are_refused_with_their_reason() {
    let bad = Path::new(env!("CARGO_MANIFEST_DIR")).join("../yard/tests/pages/bad");
    for name in ["edge", "query"] {
        let input = std::fs::read(bad.join(format!("{name}.json"))).unwrap();
        let reason = std::fs::read_to_string(bad.join(format!("{name}.reason"))).unwrap();
        let refused = check(&input).unwrap_err();
        assert!(refused.ends_with(reason.trim()), "{refused}");
    }
    let page = |parts: &str| format!(r#"{{"v":1,"title":"T","parts":[{parts}]}}"#);
    for (parts, reason) in [
        (r#"{"type":"video"}"#, "unknown variant"),
        (r#"{"type":"text","text":"a","x":1}"#, "unknown field"),
        (
            r#"{"type":"bar_chart","id":"a","bars":[]}"#,
            "parts[0].bars: must contain 1 to 64 items",
        ),
        (
            r#"{"type":"stats","error":"no"}"#,
            "parts[0]: provide items, or a filled part's error",
        ),
        (
            r#"{"type":"fold","id":"a","title":"A","parts":[]},{"type":"fold","id":"a","title":"B","parts":[]}"#,
            "parts[1].id: duplicate id",
        ),
    ] {
        let refused = check(page(parts).as_bytes()).unwrap_err();
        assert!(refused.contains(reason), "{refused}");
    }
    // A filled page holds figures, never where they come from.
    for (part, reason) in [
        (
            r#"{"type":"stats","items":[{"label":"n","value":{"query":"q","column":"n"}}]}"#,
            "parts[0].items[0].value: a filled page has figures, not a query",
        ),
        (
            r#"{"type":"timeline","from":{"query":"q","when":"w","title":"t"}}"#,
            "parts[0]: a filled page has figures, not from",
        ),
    ] {
        let filled = format!(
            r#"{{"v":1,"title":"T","queries":{{"q":"SELECT 1"}},"filled_at":1,"parts":[{part}]}}"#
        );
        assert_eq!(check(filled.as_bytes()).unwrap_err(), reason);
    }
}
