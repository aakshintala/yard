//! A page's check and its parts, drawn with no window.

use std::path::Path;

use rune::{
    App, AppSpec, ElementInfo, Env, GesturePhase, Key, KeyEvent, MagnifyEvent, Mods, Runtime,
    ScrollSpec, col,
};

use super::PageView;
use crate::client::page::{Part, check};
use crate::ui_tests::{MAC, PHONE, hold_chips};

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
    panels: bool,
}

fn drawn(page: &str, size: (f32, f32), dark: bool) -> Runtime<Shown> {
    drawn_with_panels(page, size, dark, true)
}

fn drawn_with_panels(page: &str, size: (f32, f32), dark: bool, panels: bool) -> Runtime<Shown> {
    crate::ui::post_actions::set_phone(size.0 == PHONE.0);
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
                None,
                true,
                s.panels,
            );
            let scroll = col()
                .w_full()
                .h_full()
                .fill(k.c.bg_base)
                .scroll(ScrollSpec::default())
                .key("scroll");
            let full = PageView::full_screen(
                s,
                |s| &s.page,
                |s| &mut s.page,
                &k,
                cx.window_size(),
                cx.safe_area(),
            );
            rune_kit::root(scroll.child(body), full.into_iter().collect::<Vec<_>>())
        },
    );
    let app = App::new(spec).init(move || Shown {
        page: PageView::new(page),
        dark,
        panels,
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

mod holds;
mod layout;
mod shared_rows;
mod table_tests;

#[test]
fn trends_draw_and_expose_figures_on_phone() {
    let page = r#"{"v":1,"title":"Trends","parts":[{"type":"stats","items":[{"label":"Runs","value":3,"trend":[1,2,3]},{"label":"Once","value":1,"trend":[1]}]}]}"#;
    let mut rt = drawn(page, PHONE, false);
    assert!(overflowing(&rt).is_empty());
    let elements = rt.elements();
    assert!(
        elements
            .iter()
            .any(|e| e.key.as_deref() == Some("trend-Runs"))
    );
    assert!(
        !elements
            .iter()
            .any(|e| e.key.as_deref() == Some("trend-Once"))
    );
    let rect = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("trend-Runs"))
        .unwrap()
        .rect;
    let root = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("kit-root"))
        .unwrap()
        .rect;
    let (width, _, pixels) = rt
        .capture_subtree_pixels("kit-root")
        .unwrap()
        .to_rgba()
        .unwrap();
    let scale = width as f32 / root[2];
    let x0 = ((rect[0] - root[0]) * scale).round() as usize;
    let y0 = ((rect[1] - root[1]) * scale).round() as usize;
    let w = (rect[2] * scale).round() as usize;
    let h = (rect[3] * scale).round() as usize;
    let pixel = |x: usize, y: usize| &pixels[((y0 + y) * width as usize + x0 + x) * 4..][..3];
    let background = pixel(0, 0);
    assert!(
        (0..h).any(|y| (0..w).any(|x| pixel(x, y) != background)),
        "trend has no visible ink"
    );
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Runs trend: 1, 2, 3")
    );
    let too_many = serde_json::json!({"v":1,"title":"x","parts":[{"type":"stats","items":[{"label":"x","value":1,"trend":vec![1;65]}]}]});
    assert!(check(too_many.to_string().as_bytes()).is_err());
    let query = r#"{"v":1,"title":"x","queries":{"q":"SELECT 1"},"parts":[{"type":"stats","items":[{"label":"x","value":1,"trend":{"query":"q","column":"x"}}]}]}"#;
    assert!(check(query.as_bytes()).is_ok());
}

#[test]
fn every_part_draws_at_both_sizes_and_themes_with_errors_in_their_places() {
    let good = Path::new(env!("CARGO_MANIFEST_DIR")).join("../yard/tests/pages/good");
    let pages: Vec<String> = std::fs::read_dir(good)
        .unwrap()
        .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
        .collect();
    assert!(!pages.is_empty(), "no good page fixtures found");
    let mut pages = pages;
    pages.push(FILLED.into());
    // Phone-only bundled fixtures must meet the same width/theme contract.
    for entry in
        std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/fixtures/pages")).unwrap()
    {
        pages.push(std::fs::read_to_string(entry.unwrap().path()).unwrap());
    }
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
                "Runs",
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
fn donut_legend_empty_and_validation() {
    let page = r#"{"v":1,"title":"Shares","filled_at":1,"parts":[{"type":"donut_chart","id":"share","format":"money","slices":[{"name":"Used","value":3},{"name":"Left","value":1}]},{"type":"donut_chart","id":"empty","slices":[]},{"type":"donut_chart","id":"zero","slices":[{"name":"None","value":0}]}]}"#;
    for dark in [false, true] {
        let rt = drawn(page, PHONE, dark);
        let seen = texts(&rt);
        assert!(seen.contains("Used: $3.00 (75%)"), "{seen}");
        assert!(seen.contains("Left: $1.00 (25%)"), "{seen}");
        assert_eq!(seen.matches("No figures").count(), 2);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.label.as_deref() == Some("Used: $3.00 (75%); Left: $1.00 (25%)"))
        );
        assert!(overflowing(&rt).is_empty(), "{:?}", overflowing(&rt));
    }
    let eight = page_of(
        serde_json::json!({"type":"donut_chart","id":"eight","slices":[
            {"name":"A","value":1},{"name":"B","value":1},{"name":"C","value":1},{"name":"D","value":1},
            {"name":"E","value":1},{"name":"F","value":1},{"name":"G","value":1},{"name":"H","value":1}
        ]}),
    );
    let rt = drawn(&eight, PHONE, false);
    let seen = texts(&rt);
    for name in ["A", "B", "C", "D", "E", "F", "G", "H"] {
        assert!(seen.contains(&format!("{name}: 1 (12.5%)")), "{seen}");
    }

    // A single nonzero share must paint a full ring, not just a legend or half a ring.
    let single = page_of(
        serde_json::json!({"type":"donut_chart","id":"single","slices":[{"name":"All","value":7}]}),
    );
    let mut rt = drawn(&single, PHONE, false);
    let rect = rt
        .elements()
        .iter()
        .find(|e| e.label.as_deref() == Some("All: 7 (100%)"))
        .unwrap()
        .rect;
    let (width, _height, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .unwrap()
        .to_rgba()
        .unwrap();
    let scale = width as f32 / PHONE.0;
    let pixel = |x: f32, y: f32| {
        let index = (((rect[1] + y * rect[3]) * scale) as usize * width as usize
            + ((rect[0] + x * rect[2]) * scale) as usize)
            * 4;
        &rgba[index..index + 4]
    };
    let center = pixel(0.5, 0.5);
    for (x, y) in [(0.5, 0.12), (0.88, 0.5), (0.5, 0.88), (0.12, 0.5)] {
        assert_ne!(pixel(x, y), center, "missing ring at {x}, {y}");
    }

    for slices in [
        r#"[{"name":"bad","value":-1}]"#.to_string(),
        format!("[{}]", [r#"{"name":"x","value":1}"#; 9].join(",")),
    ] {
        let bad = format!(
            r#"{{"v":1,"title":"T","parts":[{{"type":"donut_chart","id":"x","slices":{slices}}}]}}"#
        );
        assert!(check(bad.as_bytes()).is_err());
    }
}

#[test]
fn empty_state_is_drawn_and_read_on_a_phone() {
    let page = r#"{"v":1,"title":"Report","parts":[{"type":"empty","title":"No runs yet","text":"Try again later"}]}"#;
    let rt = drawn(page, PHONE, false);
    let seen = texts(&rt);
    assert!(seen.contains("No runs yet"));
    assert!(seen.contains("Try again later"));
    assert!(overflowing(&rt).is_empty());
    let tree = rt.accessibility_tree();
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.label() == Some("No runs yet. Try again later"))
    );
    for part in [
        r#"{"type":"empty","text":"Missing title"}"#,
        r#"{"type":"empty","title":"No runs","query":"q"}"#,
    ] {
        let input = format!(r#"{{"v":1,"title":"Report","parts":[{part}]}}"#);
        assert!(check(input.as_bytes()).is_err());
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
fn panels_keep_section_titles_inside_but_posts_have_none() {
    let page = r#"{"v":1,"title":"T","parts":[{"type":"heading","text":"Numbers"},{"type":"table","id":"t","columns":[{"id":"a","title":"A"}],"rows":[["one"]]},{"type":"heading","text":"Charts"},{"type":"bar_chart","id":"b","bars":[{"name":"x","value":1}]},{"type":"text","text":"explanation"}]}"#;
    let rt = drawn(page, MAC, false);
    let panel = keyed(&rt, "page.1.panel").unwrap().rect;
    let title = top(&rt, "Numbers");
    assert!(title[0] >= panel[0] && title[1] >= panel[1] && title[1] < panel[1] + panel[3]);
    let chart = keyed(&rt, "page.3.panel").unwrap().rect;
    assert!(top(&rt, "Charts")[1] < chart[1]);
    let post = drawn_with_panels(page, MAC, false, false);
    assert!(keyed(&post, "page.1.panel").is_none());
    assert!(keyed(&post, "page.3.panel").is_none());
    let single = r#"{"v":1,"title":"T","parts":[{"type":"heading","text":"Chart heading"},{"type":"bar_chart","id":"b","bars":[{"name":"x","value":1}]}]}"#;
    let chart = drawn(single, MAC, false);
    let bounds = keyed(&chart, "page.1.panel").unwrap().rect;
    let title = top(&chart, "Chart heading");
    assert!(title[1] >= bounds[1] && title[1] < bounds[1] + bounds[3]);
    let labelled = r#"{"v":1,"title":"T","parts":[{"type":"heading","text":"Outside heading"},{"type":"bar_chart","id":"b","label":"Chart label","bars":[{"name":"x","value":1}]}]}"#;
    let chart = drawn(labelled, MAC, false);
    let bounds = keyed(&chart, "page.1.panel").unwrap().rect;
    assert!(top(&chart, "Outside heading")[1] < bounds[1]);
    assert!(top(&chart, "Chart label")[1] >= bounds[1]);
}

#[test]
fn upright_values_are_visible_and_spoken() {
    let page = r#"{"v":1,"title":"T","parts":[{"type":"bar_chart","id":"a","bars":[{"name":"up","value":7},{"name":"down","value":-3},{"name":"zero","value":0}]}]}"#;
    let rt = drawn(page, MAC, false);
    let values = texts(&rt);
    assert!(
        values.lines().any(|v| v == "7")
            && values.lines().any(|v| v == "-3")
            && values.lines().any(|v| v == "0")
    );
    let positive = keyed(&rt, "page.0.bar.0").unwrap().rect;
    let negative = keyed(&rt, "page.0.bar.1").unwrap().rect;
    let up = top(&rt, "7");
    let down = top(&rt, "-3");
    let zero = top(&rt, "0");
    assert!(up[1] + up[3] <= positive[1] && down[1] >= negative[1] + negative[3]);
    assert!(zero[1] < positive[1] + positive[3]);
    for label in ["up: 7", "down: -3", "zero: 0"] {
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.label.as_deref() == Some(label))
        );
    }
}

#[test]
fn long_upright_bar_names_do_not_spill() {
    let name = "An unusually long category name that cannot fit inside one bar slot and continues with many additional descriptive words for this rendering test";
    let page = page_of(serde_json::json!({"type":"bar_chart", "id":"bars", "bars":[
        {"name":name,"value":1}, {"name":"other","value":2}, {"name":"third","value":3}
    ]}));
    let rt = drawn(&page, MAC, false);
    let label = rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some(name))
        .unwrap();
    assert!(
        label.truncate,
        "long category must be constrained to its slot"
    );
    assert!(overflowing(&rt).is_empty(), "{:?}", overflowing(&rt));
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.label.as_deref() == Some(&format!("{name}: 1")))
    );
}

#[test]
fn dense_bars_show_the_hovered_value() {
    let bars: Vec<_> = (0..40)
        .map(|i| serde_json::json!({"name": format!("bar{i}"), "value": 12345 + i}))
        .collect();
    let page = page_of(serde_json::json!({"type":"bar_chart", "id":"bars", "bars":bars}));
    let mut rt = drawn(&page, MAC, false);
    let [x, y, w, h] = keyed(&rt, "page.0-band-12").unwrap().rect;
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    settle(&mut rt);
    assert!(has(&rt, "bar12"));
    assert!(has(&rt, "12,357"));
    let readout = keyed(&rt, "readout").unwrap().rect;
    let axis_top = keyed(&rt, "y-0").unwrap().rect;
    assert!(
        axis_top[1] >= readout[1] + readout[3] + 4.0,
        "readout {readout:?}, axis {axis_top:?}"
    );
    if let Some(dir) = crate::shots::dir() {
        let (w, h, pixels) = rt
            .capture_subtree_pixels("kit-root")
            .unwrap()
            .to_rgba()
            .unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbaImage::from_raw(w, h, pixels)
            .unwrap()
            .save(dir.join("forty-bars-hover.png"))
            .unwrap();
    }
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
fn stacked_bars_show_scaled_segments_legend_and_figures_at_both_widths() {
    let page = r#"{"v":1,"title":"T","parts":[{"type":"bar_chart","id":"a","labels":["Mon","Tue"],"series":[{"name":"Build","values":[1,2]},{"name":"Review","values":[3,2]}]}]}"#;
    for size in [PHONE, MAC] {
        let rt = drawn(page, size, false);
        assert_eq!(overflowing(&rt), Vec::<String>::new());
        let elements = rt.elements();
        let segment = |key: &str| {
            elements
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let a = segment("page.0.segment.0.0");
        let b = segment("page.0.segment.0.1");
        let axis = if size == PHONE { 2 } else { 3 };
        assert!((b[axis] - 3.0 * a[axis]).abs() < 1.0, "{a:?} {b:?}");
        let seen = texts(&rt);
        assert!(seen.contains("Build") && seen.contains("Review"));
        assert!(
            elements
                .iter()
                .any(|e| e.label.as_deref() == Some("Mon: Build 1, Review 3"))
        );
        let mon = elements
            .iter()
            .find(|e| e.text.as_deref() == Some("Mon"))
            .unwrap()
            .rect;
        let tue = elements
            .iter()
            .find(|e| e.text.as_deref() == Some("Tue"))
            .unwrap()
            .rect;
        if size == PHONE {
            assert!(tue[1] > mon[1]);
        } else {
            assert_eq!(tue[1], mon[1]);
        }
    }
    let mut rt = drawn(page, MAC, false);
    let [x, y, w, h] = keyed(&rt, "page.0.segment.0.0").unwrap().rect;
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    settle(&mut rt);
    assert!(texts(&rt).contains("Mon: Build 1, Review 3"));
    let negative = page.replace("[1,2]", "[-1,2]");
    assert!(check(negative.as_bytes()).is_err());
    let mixed = page.replace(
        "\"labels\":[",
        "\"bars\":[{\"name\":\"x\",\"value\":1}],\"labels\":[",
    );
    assert!(check(mixed.as_bytes()).is_err());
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
    let mut samples = 0;
    for entry in std::fs::read_dir(&bad).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        samples += 1;
        let input = std::fs::read(&path).unwrap();
        let reason = std::fs::read_to_string(path.with_extension("reason")).unwrap();
        let refused = check(&input).unwrap_err();
        assert!(
            refused.ends_with(reason.trim()),
            "{}: {refused}",
            path.display()
        );
    }
    assert!(samples > 0, "no invalid page fixtures found");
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
    // The app repeats the service's limits: otherwise it can draw misleading figures.
    let make_page = |part: serde_json::Value| {
        serde_json::json!({"v":1,"title":"T","queries":{"q":"SELECT 1"},"parts":[part]}).to_string()
    };
    let mut written = serde_json::json!({"type":"bar_chart","id":"a","labels":vec!["d"; 64],"series":[{"name":"A","values":vec![1;64]}]});
    assert!(check(make_page(written.clone()).as_bytes()).is_ok());
    written["labels"] = serde_json::json!(vec!["d"; 65]);
    written["series"][0]["values"] = serde_json::json!(vec![1; 65]);
    assert_eq!(
        check(make_page(written.clone()).as_bytes()).unwrap_err(),
        "parts[0].labels: must contain 0 to 64 items"
    );
    written["labels"] = serde_json::json!(vec!["d"; 64]);
    assert_eq!(
        check(make_page(written).as_bytes()).unwrap_err(),
        "parts[0].series[0].values: must contain 0 to 64 items"
    );
    let mut queried = serde_json::json!({"type":"bar_chart","id":"a","from":{"query":"q","label":"day","series":vec![serde_json::json!({"name":"A","column":"a"}); 8]}});
    assert!(check(make_page(queried.clone()).as_bytes()).is_ok());
    queried["from"]["series"] =
        serde_json::json!(vec![serde_json::json!({"name":"A","column":"a"}); 9]);
    assert_eq!(
        check(make_page(queried).as_bytes()).unwrap_err(),
        "parts[0].from.series: must contain 1 to 8 items"
    );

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

fn keyed(rt: &Runtime<Shown>, key: &str) -> Option<ElementInfo> {
    let of = |e: &ElementInfo| e.key.as_deref() == Some(key);
    rt.elements().into_iter().find(of)
}

fn tap(rt: &mut Runtime<Shown>, key: &str) {
    let [x, y, w, h] = keyed(rt, key).unwrap_or_else(|| panic!("no {key}")).rect;
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    settle(rt);
}

fn type_into(rt: &mut Runtime<Shown>, key: &str, typed: &str) {
    tap(rt, key);
    for c in typed.chars() {
        rt.key(KeyEvent {
            key: Key::Text(c.to_string()),
            mods: Mods::default(),
        });
    }
    settle(rt);
}

/// Turns the wheel over `key`, `dx` points right and `dy` down.
fn scroll(rt: &mut Runtime<Shown>, key: &str, dx: f32, dy: f32) {
    let [x, y, w, h] = keyed(rt, key).unwrap().rect;
    rt.wheel_xy(x + w / 2.0, y + h / 2.0, -dx, -dy);
    settle(rt);
}

/// How many of a table's rows are built.
fn built_rows(rt: &Runtime<Shown>) -> usize {
    let row = |e: &ElementInfo| {
        e.key
            .as_deref()
            .is_some_and(|k| k.starts_with("page.0.row."))
    };
    rt.elements().into_iter().filter(row).count()
}

fn has(rt: &Runtime<Shown>, text: &str) -> bool {
    texts(rt).lines().any(|l| l == text)
}

fn top(rt: &Runtime<Shown>, text: &str) -> [f32; 4] {
    let of = |e: &ElementInfo| e.text.as_deref() == Some(text);
    let found = rt.elements().into_iter().find(of);
    found.unwrap_or_else(|| panic!("no {text}")).rect
}

/// 2,000 rows, `run-i` of value `i + extra`, the even ones grok's and the odd ones opus's.
fn runs(extra: f64) -> serde_json::Value {
    let rows: Vec<_> = (0..2000)
        .map(|i| {
            let model = ["grok", "opus"][i % 2];
            serde_json::json!([format!("run-{i}"), model, i as f64 + extra])
        })
        .collect();
    serde_json::json!({"type": "table", "id": "runs", "columns": [
        {"id": "run", "title": "Run"},
        {"id": "model", "title": "Model"},
        {"id": "n", "title": "Spent", "kind": "number"},
    ], "search": true, "filters": ["model"], "sort": true, "group": "model",
    "totals": ["n"], "rows": rows})
}

fn page_of(part: serde_json::Value) -> String {
    serde_json::json!({"v": 1, "title": "T", "filled_at": 1, "parts": [part]}).to_string()
}

#[test]
fn money_rounding_and_total_precision_match_what_search_and_filters_show() {
    let table = |rows| {
        page_of(serde_json::json!({
            "type": "table", "id": "costs", "columns": [
                {"id": "name", "title": "Name"},
                {"id": "cost", "title": "Cost", "kind": "number", "format": "money"}
            ], "search": true, "filters": ["cost"], "totals": ["cost"], "rows": rows
        }))
    };
    let mut rt = drawn(
        &table(serde_json::json!([["a", 60], ["b", 60]])),
        MAC,
        false,
    );
    assert!(has(&rt, "$60"), "{}", texts(&rt));
    tap(&mut rt, "page.0.filter.cost");
    tap(&mut rt, "page.0.choice.cost=$60");
    assert!(
        has(&rt, "a") && has(&rt, "b") && !has(&rt, "No rows"),
        "{}",
        texts(&rt)
    );

    let mut rt = drawn(
        &table(serde_json::json!([["a", 60.5], ["b", 60.5]])),
        MAC,
        false,
    );
    assert!(has(&rt, "$61"), "{}", texts(&rt));
    type_into(&mut rt, "page.0.search", "$61");
    assert!(
        has(&rt, "a") && has(&rt, "b") && !has(&rt, "No rows"),
        "{}",
        texts(&rt)
    );

    let rt = drawn(
        &table(serde_json::json!([
            ["large", 100],
            ["half", 0.5],
            ["negative half", -0.5],
            ["tiny", 0.1]
        ])),
        MAC,
        false,
    );
    assert!(
        has(&rt, "$1") && has(&rt, "-$1") && has(&rt, "<$1"),
        "{}",
        texts(&rt)
    );
    assert!(!has(&rt, "$0") && !has(&rt, "-$0"), "{}", texts(&rt));
}

#[test]
fn a_large_table_searches_filters_sorts_groups_and_totals_drawing_only_rows_in_view() {
    let mut rt = drawn(&page_of(runs(0.0)), PHONE, false);
    assert!(has(&rt, "run-0") && has(&rt, "grok"));
    assert!((1..60).contains(&built_rows(&rt)), "{}", built_rows(&rt));
    scroll(&mut rt, "page.0.scroll", 0.0, 1.0e6);
    scroll(&mut rt, "page.0.scroll", 0.0, 1.0e6);
    assert!(has(&rt, "1,999,000") && has(&rt, "Total"), "{}", texts(&rt));
    assert!(has(&rt, "run-1999") && !has(&rt, "run-0"));
    scroll(&mut rt, "page.0.scroll", 0.0, -1.0e6);
    scroll(&mut rt, "page.0.scroll", 0.0, -1.0e6);

    // The content-measured columns now fit here without scrolling sideways.
    assert!(!keyed(&rt, "page.0.scroll").unwrap().scroll_axes[0] || top(&rt, "run-0")[0] >= 0.0);

    type_into(&mut rt, "page.0.search", "RUN-199");
    assert_eq!(built_rows(&rt), 11);
    assert!(has(&rt, "20,144"), "{}", texts(&rt));
    tap(&mut rt, "page.0.filter.model");
    tap(&mut rt, "page.0.choice.model=opus");
    assert_eq!(built_rows(&rt), 6);
    assert!(has(&rt, "10,174") && !has(&rt, "grok"), "{}", texts(&rt));

    assert!(top(&rt, "run-199")[1] < top(&rt, "run-1999")[1]);
    // Ascending, then descending.
    for _ in 0..2 {
        rt.click_by_role("columnheader", "Spent");
        settle(&mut rt);
    }
    assert!(top(&rt, "run-199")[1] > top(&rt, "run-1999")[1]);
}

#[test]
fn new_figures_keep_the_search_filter_sort_fold_and_scroll() {
    let folded = |extra| {
        page_of(serde_json::json!(
            {"type": "fold", "id": "f", "title": "All runs", "parts": [runs(extra)]}
        ))
    };
    let mut rt = drawn(&folded(0.0), PHONE, false);
    rt.click_by_role("button", "All runs");
    settle(&mut rt);
    type_into(&mut rt, "page.0.0.search", "run-1");
    tap(&mut rt, "page.0.0.filter.model");
    tap(&mut rt, "page.0.0.choice.model=opus");
    for _ in 0..2 {
        rt.click_by_role("columnheader", "Spent");
        settle(&mut rt);
    }
    scroll(&mut rt, "page.0.0.scroll", 0.0, 600.0);
    let rows = |rt: &Runtime<Shown>| {
        let bounds = keyed(rt, "page.0.0.scroll").unwrap().rect;
        let row = |e: ElementInfo| {
            let key = e.key.filter(|k| k.starts_with("page.0.0.row."))?;
            (e.rect[1] + e.rect[3] > bounds[1] && e.rect[1] < bounds[1] + bounds[3])
                .then_some((key, e.rect[1]))
        };
        rt.elements()
            .into_iter()
            .filter_map(row)
            .collect::<Vec<_>>()
    };
    let before = rows(&rt);
    assert!(!before.is_empty());

    let next = check(folded(10000.0).as_bytes()).unwrap();
    rt.update(|s, _| s.page.update(next));
    settle(&mut rt);
    assert_eq!(rows(&rt), before);
    assert!(has(&rt, "Model: opus"), "{}", texts(&rt));
    let row: usize = before[2].0.rsplit('.').next().unwrap().parse().unwrap();
    let updated = row + 10000;
    assert!(
        has(&rt, &format!("{},{:03}", updated / 1000, updated % 1000)),
        "{}",
        texts(&rt)
    );
}

/// Titles Mermaid could read as its own syntax.
const AWKWARD: [&str; 11] = [
    r#"say "hi""#,
    "[a] (b) {c}",
    "a --> b; c",
    "end",
    "subgraph x",
    "%% no comment",
    "Prüfung läuft",
    "مراجعة الشيفرة",
    r"C:\new",
    "#35; &amp; <br>",
    "first line\nsecond line",
];

#[test]
fn a_diagram_draws_awkward_labels_as_written() {
    let nodes: Vec<_> = AWKWARD
        .iter()
        .enumerate()
        .map(|(i, t)| serde_json::json!({"id": format!("b{i}"), "title": t}))
        .collect();
    let mut edges: Vec<_> = (1..AWKWARD.len())
        .map(|i| serde_json::json!({"from": format!("b{}", i - 1), "to": format!("b{i}")}))
        .collect();
    edges[0]["label"] = r#"to "\n" --> end"#.into();
    edges[1]["label"] = "upper\nlower".into();
    let page = page_of(serde_json::json!(
        {"type": "graph", "id": "g", "nodes": nodes, "edges": edges}
    ));
    for size in [PHONE, MAC] {
        let rt = drawn(&page, size, false);
        assert_eq!(overflowing(&rt), Vec::<String>::new());
        // Mermaid wraps and drops a zero-width space in its own way.
        let squeeze = |t: &str| {
            t.chars()
                .filter(|c| !c.is_whitespace() && *c != '\u{200b}')
                .collect::<String>()
        };
        let seen = squeeze(&texts(&rt));
        for label in AWKWARD.iter().chain([&r#"to "\n" --> end"#]) {
            assert!(seen.contains(&squeeze(label)), "no {label:?} in {seen}");
        }
        // A line break starts a new line in a box and on a link.
        let height = |text: &str| top(&rt, text)[3];
        assert!(height("first line\nsecond line") > 1.5 * height("end"));
        assert!(height("upper\nlower") > 1.5 * height("to \"\\\u{200b}n\" --> end"));
    }
}

#[test]
fn a_diagram_opens_full_screen_zooms_and_closes_and_reads_as_text() {
    let page = r#"{"v":1,"title":"T","filled_at":1,"parts":[
{"type":"table","id":"t","columns":[{"id":"n","title":"N"}],"error":"no such column"},
{"type":"graph","id":"g","nodes":[{"id":"a","title":"Build","subtitle":"job"},{"id":"b","title":"Merge"}],"edges":[{"from":"a","to":"b","label":"then"}]},
{"type":"text","text":"After both"}]}"#;
    let mut rt = drawn(page, PHONE, false);
    for seen in ["no such column", "Build", "then", "Merge", "After both"] {
        assert!(texts(&rt).contains(seen), "no {seen} in {}", texts(&rt));
    }
    rt.click_by_role("button", "Open the diagram full screen");
    settle(&mut rt);
    let height = |rt: &Runtime<Shown>| {
        let of = |e: &ElementInfo| e.text.as_deref() == Some("Merge");
        rt.elements().into_iter().rfind(of).unwrap().rect[3]
    };
    let before = height(&rt);
    let [x, y, w, h] = keyed(&rt, "diagram.canvas").unwrap().rect;
    for (delta, phase) in [
        (0.0, GesturePhase::Began),
        (0.5, GesturePhase::Moved),
        (0.0, GesturePhase::Ended),
    ] {
        let pinch = MagnifyEvent::new(delta).at(x + w / 2.0, y + h / 2.0);
        rt.magnify_event(pinch.phase(phase));
    }
    settle(&mut rt);
    assert!(height(&rt) > before);
    tap(&mut rt, "diagram.close");
    assert!(keyed(&rt, "diagram.canvas").is_none());

    let checked = check(page.as_bytes()).unwrap();
    let Part::Graph { nodes, edges, .. } = &checked.parts[1] else {
        unreachable!()
    };
    assert_eq!(
        super::graph::as_text(nodes, edges),
        "Build (job)\nMerge\nBuild → Merge: then"
    );
}

#[test]
fn text_and_true_or_false_sort_together() {
    let page = page_of(serde_json::json!({"type": "table", "id": "t",
        "columns": [{"id": "v", "title": "Value"}], "sort": true,
        "rows": [["z"], [true], ["a"], [false]]}));
    let mut rt = drawn(&page, PHONE, false);
    rt.click_by_role("columnheader", "Value");
    settle(&mut rt);
    let down: Vec<f32> = ["a", "false", "true", "z"]
        .iter()
        .map(|t| top(&rt, t)[1])
        .collect();
    assert!(down.is_sorted(), "{down:?}");
}

#[test]
fn a_diagram_that_drew_less_than_it_was_given_says_so_in_its_place() {
    let page = r#"{"v":1,"title":"T","parts":[
{"type":"graph","id":"g","nodes":[{"id":"a","title":"Build"},{"id":"b","title":"Merge"}],"edges":[{"from":"a","to":"b"}]},
{"type":"text","text":"After it"}]}"#;
    super::graph::LOSE_LAST_LINE.set(true);
    let rt = drawn(page, PHONE, false);
    super::graph::LOSE_LAST_LINE.set(false);
    assert!(
        has(&rt, "The diagram drew 2 of 2 boxes and 0 of 1 links"),
        "{}",
        texts(&rt)
    );
    assert!(has(&rt, "After it") && !has(&rt, "Build"));
}

#[test]
fn a_full_screen_diagram_too_wide_left_to_right_runs_top_to_bottom() {
    let nodes: Vec<_> = (0..8)
        .map(|i| serde_json::json!({"id": format!("b{i}"), "title": format!("Step number {i} of the job")}))
        .collect();
    let edges: Vec<_> = (1..8)
        .map(|i| serde_json::json!({"from": format!("b{}", i - 1), "to": format!("b{i}")}))
        .collect();
    let page = page_of(serde_json::json!(
        {"type": "graph", "id": "g", "nodes": nodes, "edges": edges}
    ));
    let mut rt = drawn(&page, MAC, false);
    rt.click_by_role("button", "Open the diagram full screen");
    settle(&mut rt);
    let at = |text: &str| {
        let of = |e: &ElementInfo| e.text.as_deref() == Some(text);
        rt.elements().into_iter().rfind(of).unwrap().rect
    };
    let (first, last) = (
        at("Step number 0 of the job"),
        at("Step number 7 of the job"),
    );
    assert!(last[1] > first[1] + first[3], "{first:?} {last:?}");
}
