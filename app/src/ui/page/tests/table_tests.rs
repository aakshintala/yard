//! Table sizing and displayed figure regressions.

use super::*;

#[test]
fn table_header_matches_its_surface_in_panels_and_posts() {
    let page = r#"{"v":1,"title":"T","parts":[{"type":"table","id":"t","columns":[{"id":"a","title":"Name"}],"rows":[["row"]]}]}"#;
    let k = crate::ui::theme::kit(false);
    for (panels, expected) in [(true, k.c.layer_01), (false, k.c.bg_base)] {
        let rt = drawn_with_panels(page, MAC, false, panels);
        let elements = rt.elements();
        let header = elements
            .iter()
            .position(|e| e.key.as_deref() == Some("header"))
            .unwrap();
        let surface = std::iter::successors(Some(header), |&i| elements[i].parent)
            .map(|i| elements[i].fill)
            .find(|color| color.a > 0.0)
            .unwrap();
        assert_eq!(surface, expected);
    }
}

#[test]
fn a_time_column_is_measured_instead_of_using_the_page_width() {
    let page = r#"{"v":1,"title":"Times","parts":[{"type":"table","id":"times","columns":[{"id":"name","title":"Name"},{"id":"time","title":"Time","format":"time","width":20}],"rows":[["Example",1796294400000]]}]}"#;
    let rt = drawn(page, MAC, false);
    let wider = drawn(&page.replace("\"width\":20", "\"width\":400"), MAC, false);
    assert_eq!(
        keyed(&rt, "time").unwrap().rect[2],
        keyed(&wider, "time").unwrap().rect[2]
    );
    assert!(texts(&rt).contains("3 Dec"));
}

#[test]
fn content_columns_share_gaps_and_long_names_wrap() {
    let page = r#"{"v":1,"title":"T","parts":[{"type":"table","id":"t","columns":[{"id":"n","title":"Name"},{"id":"a","title":"A","kind":"number"},{"id":"b","title":"B","kind":"number"},{"id":"c","title":"C","kind":"number"}],"rows":[["a particularly long model name that wraps",11,22,33]]}]}"#;
    let wide = drawn(page, (800.0, 600.0), false);
    let rects = [
        "a particularly long model name that wraps",
        "11",
        "22",
        "33",
    ]
    .map(|s| top(&wide, s));
    let gaps = [
        rects[1][0] - rects[0][0] - rects[0][2],
        rects[2][0] - rects[1][0] - rects[1][2],
        rects[3][0] - rects[2][0] - rects[2][2],
    ];
    assert!(
        (gaps[0] - gaps[1]).abs() < 2.0 && (gaps[1] - gaps[2]).abs() < 2.0,
        "{gaps:?}"
    );
    let narrow = drawn(page, (280.0, 600.0), false);
    assert!(top(&narrow, "a particularly long model name that wraps")[3] > rects[0][3]);
}

#[test]
fn wide_content_still_scrolls_sideways() {
    let page = r#"{"v":1,"title":"T","parts":[{"type":"table","id":"t","columns":[{"id":"n","title":"Name"},{"id":"a","title":"A very long first heading","kind":"number"},{"id":"b","title":"A very long second heading","kind":"number"}],"rows":[["row name",11,22]]}]}"#;
    let mut rt = drawn(page, (280.0, 600.0), false);
    let before = top(&rt, "row name")[0];
    scroll(&mut rt, "page.0.scroll", 40.0, 0.0);
    assert!(top(&rt, "row name")[0] < before);
}

#[test]
fn filtered_total_can_set_the_whole_dollar_precision() {
    let page = r#"{"v":1,"title":"Totals","parts":[{"type":"table","id":"cost","search":true,"totals":["cost"],"columns":[{"id":"name","title":"Name"},{"id":"cost","title":"Cost","kind":"number","format":"money"}],"rows":[["keep one",70],["keep two",70],["other",-60]]}]}"#;
    let mut rt = drawn(page, MAC, false);
    assert!(has(&rt, "$70.00") && has(&rt, "$80.00"));
    type_into(&mut rt, "page.0.search", "keep");
    assert!(has(&rt, "$70") && has(&rt, "$140"), "{}", texts(&rt));
    assert!(!has(&rt, "$70.00"));
}

#[test]
fn searching_without_commas_finds_the_written_money() {
    let page = r#"{"v":1,"title":"Search","parts":[{"type":"table","id":"cost","search":true,"columns":[{"id":"cost","title":"Cost","kind":"number","format":"money"}],"rows":[[1283],[456]]}]}"#;
    let mut rt = drawn(page, MAC, false);
    type_into(&mut rt, "page.0.search", "1283");
    assert!(has(&rt, "$1,283"));
    assert!(!has(&rt, "$456"));
}

#[test]
fn small_tables_show_all_rows_without_an_inner_vertical_scroll() {
    for count in [20, 21] {
        let rows: Vec<_> = (0..count).map(|n| vec![n]).collect();
        let page = page_of(
            serde_json::json!({"type": "table", "id": "rows", "columns": [{"id": "n", "title": "Count"}], "rows": rows}),
        );
        let rt = drawn(&page, MAC, false);
        let scroll = keyed(&rt, "page.0.scroll").unwrap();
        assert_eq!(scroll.scroll_axes[1], count > 20);
        if count == 20 {
            assert!(has(&rt, "19"));
        } else {
            let bottom = scroll.rect[1] + scroll.rect[3];
            assert!(
                rt.elements().iter().any(|e| {
                    e.key
                        .as_deref()
                        .is_some_and(|key| key.starts_with("page.0.row."))
                        && e.rect[1] < bottom
                        && e.rect[1] + e.rect[3] > bottom
                }),
                "a partial row should signal more rows"
            );
        }
    }
}

#[test]
fn money_columns_show_consistent_precision_and_separators() {
    let page = r#"{"v":1,"title":"Money","parts":[{"type":"table","id":"cost","columns":[{"id":"large","title":"Large","kind":"number","format":"money"},{"id":"small","title":"Small","kind":"number","format":"money"}],"rows":[[1283,1.25],[0.1,0.1],[-0.1,-0.1]]}]}"#;
    let rt = drawn(page, MAC, false);
    let seen = texts(&rt);
    for expected in ["$1,283", "<$1", "-<$1", "$1.25", "$0.10", "-$0.10"] {
        assert!(seen.contains(expected), "missing {expected}: {seen}");
    }
}
