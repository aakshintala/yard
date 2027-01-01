//! Layout, reading order and sample renders for pages.

use super::*;

/// The page `yard/briefs/spend-page.md` gives a role to publish, with made-up figures.
fn spend_sample() -> String {
    let brief = include_str!("../../../../../yard/briefs/spend-page.md");
    let json = brief
        .split("```json\n")
        .nth(1)
        .unwrap()
        .split("\n```")
        .next()
        .unwrap();
    let mut page: serde_json::Value = serde_json::from_str(json).unwrap();
    let parts = page["parts"].as_array_mut().unwrap();
    for (item, value) in parts[0]["items"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip([18.5, 133.57, 133.57, 7.0])
    {
        item["value"] = serde_json::json!(value);
        if item.get("trend").is_some() {
            item["trend"] = serde_json::json!([123, 0, 88, 154, 259, 133, 178, 18.5]);
        }
    }
    parts[7].as_object_mut().unwrap().remove("from");
    parts[7]["rows"] = serde_json::json!([
        ["Example subscription", 75, 1796294400000_i64],
        ["Other plan (old reading)", 30, 1796380800000_i64]
    ]);
    page["queries"].as_object_mut().unwrap().remove("runs");
    page["data"] = serde_json::json!({"runs": {
        "columns": ["day", "model", "work", "usd", "missing"],
        "rows": [
            ["Thu 24", "Example model", "build", 92.5, 0],
            ["Thu 24", "Another model", "review", 30.5, 1],
            ["Fri 25", null, null, 0, 0],
            ["Sat 26", "Example model", "build", 61, 0],
            ["Sat 26", "Example model", "diagnose", 27, 0],
            ["Sun 27", "Another model", "review", 154, 2],
            ["Mon 28", "Example model", "build", 210.25, 0],
            ["Mon 28", "Another model", "review", 48.75, 0],
            ["Tue 29", "Example model", "build", 133, 0],
            ["Wed 30", "Third model", "role runs", 76.5, 1],
            ["Wed 30", "Example model", "build", 101.5, 0],
            ["Today", "Example model", "build", 15.5, 0],
            ["Today", "Third model", "role runs", 3, 0]
        ]
    }});
    page.to_string()
}

/// A table that groups by the wrong column shows the owner models as kinds of work, each with a wrong sum.
#[test]
fn the_spend_page_shows_and_filters_days_models_and_kinds_of_work() {
    let mut rt = drawn(&spend_sample(), (PHONE.0, 2000.0), false);
    let part = |rt: &Runtime<Shown>, from: &str, to: &str| {
        let all = texts(rt).replace('\n', " ");
        let (_, after) = all
            .split_once(from)
            .unwrap_or_else(|| panic!("no {from} in {all}"));
        let (part, _) = after
            .split_once(to)
            .unwrap_or_else(|| panic!("no {to} in {all}"));
        part.trim().to_string()
    };
    let days = |rt: &Runtime<Shown>| part(rt, "Spend each day", "By model");
    let models = |rt: &Runtime<Shown>| part(rt, "By model", "By kind of work");
    let work = |rt: &Runtime<Shown>| part(rt, "By kind of work", "Subscription quota left");

    let all_days = "Thu 24 $123 Fri 25 $0 Sat 26 $88 Sun 27 $154 Mon 28 $259 Tue 29 $133 Wed 30 $178 Today $19";
    let all_models =
        "Model Spend No cost Example model $641 0 Another model $233 3 Third model $80 1";
    let all_work = "Work Spend No cost build $614 0 review $233 3 role runs $80 1 diagnose $27 0";
    assert_eq!(days(&rt), all_days);
    assert_eq!(models(&rt), all_models);
    assert_eq!(work(&rt), all_work);

    // Monday: the bars stay whole and both tables are cut to it.
    tap(&mut rt, "page.1.mark.4");
    assert_eq!(days(&rt), all_days);
    assert_eq!(
        models(&rt),
        "Mon 28 Model Spend No cost Example model $210 0 Another model $49 0"
    );
    assert_eq!(
        work(&rt),
        "Mon 28 Work Spend No cost build $210 0 review $49 0"
    );
    tap(&mut rt, "page.show-all");

    // A model: its own table stays whole.
    tap(&mut rt, "page.3.row.1");
    assert_eq!(
        days(&rt),
        "Another model Thu 24 $31 Fri 25 $0 Sat 26 $0 Sun 27 $154 Mon 28 $49 Tue 29 $0 Wed 30 $0 Today $0"
    );
    assert_eq!(models(&rt), all_models);
    assert_eq!(work(&rt), "Another model Work Spend No cost review $233 3");
    tap(&mut rt, "page.show-all");

    // A kind of work only part of one model's spend went on.
    tap(&mut rt, "page.5.row.3");
    assert_eq!(
        days(&rt),
        "diagnose Thu 24 $0 Fri 25 $0 Sat 26 $27 Sun 27 $0 Mon 28 $0 Tue 29 $0 Wed 30 $0 Today $0"
    );
    assert_eq!(
        models(&rt),
        "diagnose Model Spend No cost Example model $27 0"
    );
    assert_eq!(work(&rt), all_work);
}

#[test]
fn spend_page_sample_renders_at_requested_widths() {
    let page = spend_sample();
    for (name, size, dark, held) in [
        ("1440-light", (1440.0, 2000.0), false, false),
        ("1018-light", (1018.0, 2000.0), false, false),
        ("1018-light-held", (1018.0, 2000.0), false, true),
        ("700-light", (700.0, 2000.0), false, false),
        ("phone-light", (PHONE.0, 2000.0), false, false),
        ("phone-light-held", (PHONE.0, 2000.0), false, true),
        ("1440-dark", (1440.0, 2000.0), true, false),
    ] {
        let mut rt = drawn(&page, size, dark);
        if held {
            tap(&mut rt, "page.1.mark.4");
        }
        assert!(
            overflowing(&rt).is_empty(),
            "{name}: {:?}",
            overflowing(&rt)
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
                .save(dir.join(format!("spend-{name}.png")))
                .unwrap();
        }
    }
}

#[test]
fn five_numbers_fit_one_row_at_their_minimum_width() {
    let page = r#"{"v":1,"title":"Stats","parts":[{"type":"stats","items":[{"label":"One","value":1},{"label":"Two","value":2},{"label":"Three","value":3},{"label":"Four","value":4},{"label":"Five","value":5}]}]}"#;
    let rt = drawn(page, (848.0, 600.0), false);
    let first = top(&rt, "One");
    let fifth = top(&rt, "Five");
    assert_eq!(first[1], fifth[1]);
    assert!(fifth[0] > first[0]);
}

#[test]
fn table_sections_balance_without_changing_reading_order_or_moving_on_refresh() {
    let page = |counts: [usize; 3], width: usize| {
        let mut parts = Vec::new();
        for (i, count) in counts.into_iter().enumerate() {
            parts.push(serde_json::json!({"type":"heading","text":format!("Section {i}")}));
            parts.push(serde_json::json!({"type":"table","id":format!("t{i}"),"columns":[{"id":"name","title":"Name","width":width}],"rows":vec![vec!["row"];count]}));
        }
        serde_json::json!({"v":1,"title":"Tables","parts":parts}).to_string()
    };
    for (width, columns) in [(939.0, false), (940.0, true)] {
        let mut rt = drawn(&page([10, 1, 1], 160), (width, 1200.0), false);
        let a = top(&rt, "Section 0");
        let b = top(&rt, "Section 1");
        let c = top(&rt, "Section 2");
        if columns {
            assert!(
                b[0] > a[0] && c[0] == b[0] && c[1] > b[1],
                "{a:?} {b:?} {c:?}"
            );
            let next = check(page([1, 10, 1], 160).as_bytes()).unwrap();
            rt.update(|s, _| s.page.update(next));
            settle(&mut rt);
            assert_eq!(top(&rt, "Section 2")[0], c[0]);
        } else {
            assert!(a[0] == b[0] && b[0] == c[0] && a[1] < b[1] && b[1] < c[1]);
        }
        let elements = rt.elements();
        let pos = |label: &str| {
            elements
                .iter()
                .position(|e| e.text.as_deref() == Some(label))
                .unwrap()
        };
        assert!(pos("Section 0") < pos("Section 1") && pos("Section 1") < pos("Section 2"));
    }
    let rt = drawn(&page([1, 1, 1], 500), (940.0, 1200.0), false);
    assert!(top(&rt, "Section 0")[0] < top(&rt, "Section 1")[0]);
}

#[test]
fn boxed_table_grows_to_the_other_column_or_its_last_row() {
    let page = |count| {
        let mut parts = Vec::new();
        for (i, rows) in [count, 5, 13].into_iter().enumerate() {
            parts.push(serde_json::json!({"type":"heading", "text":format!("Section {i}")}));
            parts.push(serde_json::json!({"type":"table", "id":format!("t{i}"), "columns":[{"id":"name","title":"Name"}], "rows":(0..rows).map(|n| vec![format!("item {i}-{n}")]).collect::<Vec<_>>() }));
        }
        serde_json::json!({"v":1,"title":"T","parts":parts}).to_string()
    };
    let rt = drawn(&page(40), (1000.0, 1400.0), false);
    let left = keyed(&rt, "page.1.panel").unwrap().rect;
    let right = keyed(&rt, "page.5.panel").unwrap().rect;
    assert!(
        (left[1] + left[3] - right[1] - right[3]).abs() < 2.0,
        "{left:?} {right:?}"
    );
    let rt = drawn(&page(21), (1000.0, 1400.0), false);
    let left = keyed(&rt, "page.1.panel").unwrap().rect;
    let right = keyed(&rt, "page.5.panel").unwrap().rect;
    assert!(left[1] + left[3] < right[1] + right[3]);
    assert!(has(&rt, "item 0-20"));
}

#[test]
fn page_layout_keeps_charts_in_reading_order_and_numbers_distinct() {
    let page = r#"{"v":1,"title":"Page title","filled_at":1,"parts":[
{"type":"heading","text":"Section"},
{"type":"text","text":"Introduction"},
{"type":"stats","items":[{"label":"Count","value":12345},{"label":"Two","value":22},{"label":"Three","value":33},{"label":"Four","value":44}]},
{"type":"bar_chart","id":"a","label":"First chart","bars":[]},
{"type":"line_chart","id":"b","label":"Second chart","error":"Missing figures"},
{"type":"donut_chart","id":"c","label":"Third chart","slices":[]}
]}"#;
    for size in [PHONE, MAC, (695.0, 844.0), (696.0, 844.0)] {
        let rt = drawn(page, size, false);
        let first = keyed(&rt, "page.3.panel").unwrap().rect;
        let second = keyed(&rt, "page.4.panel").unwrap().rect;
        let third = keyed(&rt, "page.5.panel").unwrap().rect;
        assert!((first[0] - 0.0).abs() < 1.0, "{first:?}");
        assert!(first[2] <= 1200.5, "{first:?}");
        assert!((third[2] - size.0.min(1200.0)).abs() < 1.0, "{third:?}");
        if size.0 >= 696.0 {
            assert!((first[1] - second[1]).abs() < 1.0, "{first:?} {second:?}");
            assert!(
                first[2] >= 339.5 && second[0] > first[0],
                "{first:?} {second:?}"
            );
            assert!(third[1] > second[1] && third[2] > first[2], "{third:?}");
        } else {
            assert!(
                second[1] > first[1] && third[1] > second[1],
                "{first:?} {second:?} {third:?}"
            );
        }
        let elements = rt.elements();
        let position = |key: &str| {
            elements
                .iter()
                .position(|e| e.key.as_deref() == Some(key))
                .unwrap()
        };
        assert!(position("page.3") < position("page.4") && position("page.4") < position("page.5"));
        let title = top(&rt, "Page title");
        let heading = top(&rt, "Section");
        let body = top(&rt, "Introduction");
        let label = top(&rt, "Count");
        let number = top(&rt, "12,345");
        assert!(title[3] > heading[3] && heading[3] > body[3] && body[3] > label[3]);
        assert!(number[3] > heading[3] && number[3] > label[3]);
        if size == PHONE {
            assert!(top(&rt, "Four")[1] > label[1]);
        }
        assert!(heading[1] - (title[1] + title[3]) > body[1] - (heading[1] + heading[3]));
    }
    let nested = r#"{"v":1,"title":"Nested","filled_at":1,"parts":[
{"type":"fold","id":"f","title":"Open fold","open":true,"parts":[
{"type":"bar_chart","id":"a","label":"Fold first","bars":[]},
{"type":"line_chart","id":"b","label":"Fold second","labels":[],"series":[{"name":"Jobs","values":[]}]}]},
{"type":"timeline","items":[{"when":"Now","title":"Event","parts":[
{"type":"bar_chart","id":"c","label":"Event first","bars":[]},
{"type":"donut_chart","id":"d","label":"Event second","slices":[]}]}]}]}"#;
    for size in [PHONE, MAC] {
        let rt = drawn(nested, size, false);
        for (a, b) in [
            ("page.0.0.panel", "page.0.1.panel"),
            ("page.1.0.0.panel", "page.1.0.1.panel"),
        ] {
            let a = keyed(&rt, a).unwrap().rect;
            let b = keyed(&rt, b).unwrap().rect;
            if size == MAC {
                assert!((a[1] - b[1]).abs() < 1.0 && b[0] > a[0], "{a:?} {b:?}");
            } else {
                assert!(b[1] > a[1], "{a:?} {b:?}");
            }
        }
    }
}

#[test]
fn keyboard_crosses_paired_charts_in_file_order() {
    let page = r#"{"v":1,"title":"Order","filled_at":1,"parts":[
{"type":"fold","id":"before","title":"Before charts","parts":[]},
{"type":"bar_chart","id":"one","bars":[]},
{"type":"line_chart","id":"two","error":"No data"},
{"type":"fold","id":"after","title":"After charts","parts":[]}
]}"#;
    for size in [PHONE, MAC] {
        let mut rt = drawn(page, size, false);
        let mut seen = Vec::new();
        for _ in 0..20 {
            rt.key(KeyEvent {
                key: Key::Tab,
                mods: Mods::default(),
            });
            settle(&mut rt);
            if let Some(name) = rt
                .elements()
                .into_iter()
                .find(|e| e.focused)
                .and_then(|e| e.accessible_name.or(e.label))
                && (name == "Before charts" || name == "After charts")
            {
                seen.push(name);
                if seen.len() == 2 {
                    break;
                }
            }
        }
        assert_eq!(seen, ["Before charts", "After charts"]);
    }
}

#[test]
fn bundled_samples_render_at_both_widths_and_themes() {
    for (name, page) in [
        (
            "report",
            include_str!("../../../fixtures/pages/report.json"),
        ),
        (
            "spending",
            include_str!("../../../fixtures/pages/spending.json"),
        ),
    ] {
        for (width, size) in [("phone", PHONE), ("mac", MAC)] {
            for dark in [false, true] {
                let mut rt = drawn(page, size, dark);
                assert!(overflowing(&rt).is_empty());
                if let Some(dir) = crate::shots::dir() {
                    let (w, h, pixels) = rt
                        .capture_subtree_pixels("kit-root")
                        .unwrap()
                        .to_rgba()
                        .unwrap();
                    std::fs::create_dir_all(&dir).unwrap();
                    let mode = if dark { "dark" } else { "light" };
                    image::RgbaImage::from_raw(w, h, pixels)
                        .unwrap()
                        .save(dir.join(format!("page-{name}-{width}-{mode}.png")))
                        .unwrap();
                }
            }
        }
    }
}
