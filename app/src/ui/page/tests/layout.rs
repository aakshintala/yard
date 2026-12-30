//! Layout, reading order and sample renders for pages.

use super::*;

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
        let first = keyed(&rt, "page.3").unwrap().rect;
        let second = keyed(&rt, "page.4").unwrap().rect;
        let third = keyed(&rt, "page.5").unwrap().rect;
        assert!((first[0] - 0.0).abs() < 1.0, "{first:?}");
        assert!(first[2] <= 760.5, "{first:?}");
        assert!((third[2] - size.0.min(760.0)).abs() < 1.0, "{third:?}");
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
        let number = top(&rt, "12345");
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
        for (a, b) in [("page.0.0", "page.0.1"), ("page.1.0.0", "page.1.0.1")] {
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
