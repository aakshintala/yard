//! Parts that share rows must show right sums, and pages without them must
//! stay readable by installed apps.

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::store::Store;
use crate::testing::TempDir;
use crate::types::Timestamp;
use serde_json::{Value, json};
use std::sync::Arc;

/// The rows as a query, and as an author writes them.
const SQL: &str = "SELECT 'Mon' AS day, 'B' AS model, 2 AS usd
    UNION ALL SELECT 'Sun', NULL, 0
    UNION ALL SELECT 'Mon', 'A', 1
    UNION ALL SELECT 'Tue', 'B', NULL
    UNION ALL SELECT 'Tue', 'C', 3
    UNION ALL SELECT NULL, 'A', 2";

fn written() -> Value {
    json!({ "columns": ["day", "model", "usd"], "rows": [
        ["Mon", "B", 2], ["Sun", null, 0], ["Mon", "A", 1],
        ["Tue", "B", null], ["Tue", "C", 3], [null, "A", 2]
    ] })
}

/// One of each part that can share rows, and what its plain form says.
fn parts() -> Vec<(Value, &'static str)> {
    let models = json!([
        { "id": "model", "title": "Model" },
        { "id": "usd", "title": "Spend", "kind": "number" }
    ]);
    vec![
        (
            json!({ "type": "bar_chart", "id": "days", "of": "runs", "by": "day", "sum": "usd" }),
            "days\nMon: 3\nSun: 0\nTue: 3",
        ),
        (
            json!({ "type": "bar_chart", "id": "stack", "of": "runs", "by": "day", "sum": "usd", "split": "model" }),
            "stack\nMon | Tue\nB: 2 | 0\nA: 1 | 0\nC: 0 | 3",
        ),
        (
            json!({ "type": "line_chart", "id": "line", "of": "runs", "by": "day", "sum": "usd" }),
            "line\nMon | Sun | Tue\nusd: 3 | 0 | 3",
        ),
        (
            json!({ "type": "line_chart", "id": "lines", "of": "runs", "by": "day", "sum": "usd", "split": "model" }),
            "lines\nMon | Tue\nB: 2 | 0\nA: 1 | 0\nC: 0 | 3",
        ),
        (
            json!({ "type": "donut_chart", "id": "share", "of": "runs", "by": "model", "sum": "usd" }),
            "share\nA: 3 (37.5%)\nC: 3 (37.5%)\nB: 2 (25%)",
        ),
        (
            json!({ "type": "table", "id": "models", "of": "runs", "by": "model", "columns": models }),
            "Model | Spend\nA | 3\nC | 3\nB | 2",
        ),
        (
            json!({ "type": "table", "id": "rows", "of": "runs", "columns": models, "filter": false }),
            "Model | Spend\nB | 2\n | 0\nA | 1\nB | \nC | 3\nA | 2",
        ),
        (
            json!({ "type": "stats", "items": [{ "label": "All", "value": { "of": "runs", "sum": "usd" } }] }),
            "All: 8",
        ),
    ]
}

fn page(key: &str, runs: Value, parts: Value) -> Value {
    json!({ "v": 1, "title": "T", key: { "runs": runs }, "parts": parts })
}

fn check(page: &Value) -> Result<Page, Vec<Refusal>> {
    parse(page.to_string().as_bytes())
}

fn filled(page: &Value) -> Value {
    let dir = TempDir::new("pages", "shared");
    let clock = Arc::new(FakeClock::new(Timestamp(1234)));
    let store = Store::open(&dir.join("yard.db"), clock).unwrap();
    fill(&check(page).unwrap(), &store).unwrap()
}

/// The plain form of a filled page, as a post keeps it.
fn filled_text(mut page: Value) -> String {
    page.as_object_mut().unwrap().remove("filled_at");
    page.as_object_mut().unwrap().remove("errors");
    plain_text(&serde_json::from_value(page).unwrap()).unwrap()
}

/// `SELECT`s `count` rows of a text `t`, all different, and `n`, 1.
fn many(count: usize) -> String {
    format!(
        "WITH RECURSIVE x(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM x WHERE i < {count})
         SELECT 'r' || i AS t, 1 AS n FROM x"
    )
}

#[test]
fn each_part_shows_the_same_groups_from_written_rows_and_from_a_query() {
    for (part, text) in parts() {
        let expected = format!("T\n{text}");
        let by_hand = check(&page("data", written(), json!([part]))).unwrap();
        assert_eq!(plain_text(&by_hand).unwrap(), expected);
        let asked = page("queries", json!(SQL), json!([part]));
        let before = plain_text(&check(&asked).unwrap()).unwrap();
        assert!(before.contains("Filled by query: runs"), "{before}");
        assert_eq!(filled_text(filled(&asked)), expected);
    }
}

#[test]
fn a_filled_page_holds_shared_rows_once_and_no_key_an_installed_app_refuses() {
    let all: Vec<Value> = parts().into_iter().map(|(part, _)| part).collect();
    let mut asked = page("queries", json!(SQL), json!(all));
    asked["queries"]["own"] = json!("SELECT 7 AS n");
    let own = json!({ "label": "Own", "value": { "query": "own", "column": "n" } });
    asked["parts"][7]["items"].as_array_mut().unwrap().push(own);
    let page_with = filled(&asked);
    assert_eq!(page_with["data"], json!({ "runs": written() }));
    assert_eq!(page_with["queries"], json!({ "own": "SELECT 7 AS n" }));
    for (n, part) in all[..7].iter().enumerate() {
        for (key, value) in part.as_object().unwrap() {
            if key != "columns" {
                assert_eq!(&page_with["parts"][n][key], value, "{key}");
            }
        }
    }
    let items = &page_with["parts"][7]["items"];
    assert_eq!(items[0]["value"], json!({ "of": "runs", "sum": "usd" }));
    assert_eq!(items[1]["value"], 7);

    // Rows nobody reads are no reason for the key either.
    let chart = json!({ "type": "bar_chart", "id": "b", "bars": [{ "name": "A", "value": 1 }] });
    let columns = json!([{ "id": "a", "title": "A" }]);
    let plain = filled(&page(
        "data",
        written(),
        json!([
            chart,
            { "type": "donut_chart", "id": "d", "slices": [] },
            { "type": "line_chart", "id": "l", "labels": [], "series": [{ "name": "s", "values": [] }] },
            { "type": "table", "id": "t", "columns": columns, "rows": [] },
            { "type": "stats", "items": [{ "label": "x", "value": 1 }] }
        ]),
    ));
    assert!(plain.get("data").is_none(), "{plain}");
    for part in plain["parts"].as_array().unwrap() {
        for key in ["of", "by", "sum", "split", "filter"] {
            assert!(part.get(key).is_none(), "{key} in {part}");
        }
    }
}

#[test]
fn a_part_that_misuses_shared_rows_is_refused() {
    let bar = parts().remove(0).0;
    let table = parts().remove(5).0;
    let with = |part: &Value, key: &str, value: Value| {
        let mut part = part.clone();
        part[key] = value;
        part
    };
    let without = |part: &Value, key: &str| {
        let mut part = part.clone();
        part.as_object_mut().unwrap().remove(key);
        part
    };
    let own = json!({ "type": "bar_chart", "id": "b", "bars": [{ "name": "A", "value": 1 }] });
    let from = json!({ "query": "runs", "name": "day", "value": "usd" });
    let both = "not both";
    let cases = [
        (with(&bar, "of", json!("other")), "no query or data"),
        (with(&bar, "bars", own["bars"].clone()), both),
        (with(&bar, "from", from.clone()), both),
        (with(&table, "rows", json!([])), both),
        (with(&table, "from", json!({ "query": "runs" })), both),
        (with(&parts().remove(2).0, "labels", json!([])), both),
        (with(&parts().remove(4).0, "from", from), both),
        (without(&bar, "by"), "of needs by and sum"),
        (without(&bar, "sum"), "of needs by and sum"),
        (with(&own, "by", json!("day")), "need of"),
        (with(&own, "filter", json!(false)), "filter needs of"),
        (with(&bar, "filter", json!(true)), "only be false"),
        (with(&table, "by", json!("day")), "by must be one of"),
        (
            with(
                &table,
                "columns",
                json!([{ "id": "model", "title": "M" }, { "id": "usd", "title": "S" }]),
            ),
            "must be a number column",
        ),
        (
            json!({ "type": "stats", "filter": false, "items": [{ "label": "x", "value": 1 }] }),
            "filter needs of",
        ),
    ];
    for (part, reason) in cases {
        let errors = check(&page("queries", json!(SQL), json!([part]))).unwrap_err();
        let found = errors.iter().any(|e| e.reason.contains(reason));
        assert!(found, "{part}: {errors:?}");
    }
}

#[test]
fn written_rows_that_cannot_be_grouped_are_refused() {
    let rows = |columns: Value, rows: Value| json!({ "columns": columns, "rows": rows });
    let bar = json!({ "type": "bar_chart", "id": "b", "of": "runs", "by": "t", "sum": "n" });
    let split = json!({ "type": "bar_chart", "id": "b", "of": "runs", "by": "t", "sum": "n", "split": "s" });
    let donut = json!({ "type": "donut_chart", "id": "b", "of": "runs", "by": "t", "sum": "n" });
    let wide: Vec<String> = (0..17).map(|n| format!("c{n}")).collect();
    let names = |count: usize| -> Value { (0..count).map(|n| json!([n.to_string(), 1])).collect() };
    let splits =
        |count: usize| -> Value { (0..count).map(|n| json!(["a", 1, n.to_string()])).collect() };
    let two = json!(["t", "n"]);
    let three = json!(["t", "n", "s"]);
    for (part, good) in [
        (&bar, rows(two.clone(), names(64))),
        (&split, rows(three.clone(), splits(8))),
        (&donut, rows(two.clone(), names(8))),
    ] {
        check(&page("data", good, json!([part]))).unwrap();
    }
    for (part, bad, reason) in [
        (&bar, rows(two.clone(), names(65)), "64 points"),
        (&split, rows(three.clone(), splits(9)), "8 series"),
        (&donut, rows(two.clone(), names(9)), "8 slices"),
        (&bar, rows(two.clone(), names(2001)), "0 to 2000"),
        (&bar, rows(json!(wide), json!([])), "1 to 16 columns"),
        (&bar, rows(json!(["t", "t"]), json!([])), "duplicate column"),
        (&bar, rows(two.clone(), json!([["a"]])), "row must match"),
        (&bar, rows(json!(["t"]), json!([["a"]])), "missing column n"),
        (&bar, rows(two.clone(), json!([[1, 1]])), "must hold text"),
        (
            &bar,
            rows(two.clone(), json!([["a", "1"]])),
            "must hold numbers",
        ),
        (&donut, rows(two.clone(), json!([["a", -1]])), "nonnegative"),
        (
            &split,
            rows(three.clone(), json!([["a", -1, "x"]])),
            "nonnegative",
        ),
    ] {
        let errors = check(&page("data", bad, json!([part]))).unwrap_err();
        let found = errors.iter().any(|e| e.reason.contains(reason));
        assert!(found, "{reason}: {errors:?}");
    }
    let mut twice = page("data", rows(two, names(1)), json!([bar]));
    twice["queries"] = json!({ "runs": "SELECT 1" });
    let errors = check(&twice).unwrap_err();
    assert!(
        errors.iter().any(|e| e.reason == "name is also a query"),
        "{errors:?}"
    );
}

#[test]
fn a_query_read_with_of_may_return_2000_rows_and_16_columns() {
    let stat = json!([{ "type": "stats", "items": [{ "label": "n", "value": { "of": "runs", "sum": "n" } }] }]);
    let most = filled(&page("queries", json!(many(2000)), stat.clone()));
    assert_eq!(filled_text(most), "T\nn: 2000");
    let none = filled(&page(
        "queries",
        json!("SELECT 1 AS n WHERE 0"),
        stat.clone(),
    ));
    assert_eq!(filled_text(none), "T\nn: 0");
    let over = filled(&page("queries", json!(many(2001)), stat.clone()));
    let reason = "query returned more than 2000 rows";
    assert_eq!(over["errors"]["runs"], reason);
    assert_eq!(over["parts"][0]["error"], reason);
    assert!(over.get("data").is_none());
    let wide = |more: usize| {
        let columns: Vec<String> = (0..more).map(|n| format!("{n} AS c{n}")).collect();
        let sql = format!("SELECT 1 AS n, {}", columns.join(", "));
        filled(&page("queries", json!(sql), stat.clone()))
    };
    assert_eq!(filled_text(wide(15)), "T\nn: 1", "16 columns");
    let wide = wide(16);
    let error = wide["parts"][0]["error"].as_str().unwrap();
    assert!(error.contains("1 to 16 columns"), "{error}");
}

#[test]
fn a_wrong_column_fails_only_the_parts_that_use_it() {
    let sql = "SELECT 'a' AS t, 1 AS n, 'x' AS word, 2 AS figure";
    let bar = |by: &str, sum: &str| json!({ "type": "bar_chart", "id": format!("{by}-{sum}"), "of": "runs", "by": by, "sum": sum });
    let asked = json!([
        bar("t", "n"),
        bar("figure", "n"),
        bar("t", "word"),
        bar("t", "gone")
    ]);
    let page = filled(&page("queries", json!(sql), asked));
    let errors: Vec<&Value> = (0..4).map(|n| &page["parts"][n]["error"]).collect();
    assert_eq!(
        errors,
        [
            &Value::Null,
            &json!("column figure must hold text"),
            &json!("column word must hold numbers"),
            &json!("missing column gone"),
        ]
    );
    assert_eq!(page["data"]["runs"]["rows"], json!([["a", 1, "x", 2]]));
}

#[test]
fn an_infinity_or_a_blob_is_an_error_and_never_a_zero_or_a_made_up_name() {
    let sql = "SELECT 'a' AS t, 1 AS n, 1e999 AS endless, x'4142' AS bytes";
    let bar = |by: &str, sum: &str| json!({ "type": "bar_chart", "id": format!("{by}-{sum}"), "of": "runs", "by": by, "sum": sum });
    let list = |id: &str| json!({ "type": "table", "id": id, "of": "runs", "columns": [{ "id": id, "title": "C" }] });
    let parts = json!([
        bar("t", "n"),
        bar("t", "endless"),
        bar("bytes", "n"),
        bar("endless", "n"),
        list("bytes"),
        list("endless")
    ]);
    let page = filled(&page("queries", json!(sql), parts));
    let errors: Vec<&Value> = (0..6).map(|n| &page["parts"][n]["error"]).collect();
    assert_eq!(
        errors,
        [
            &Value::Null,
            &json!("column endless must hold numbers"),
            &json!("column bytes must hold text"),
            &json!("column endless must hold text"),
            &json!("column bytes must hold text or numbers"),
            &json!("column endless must hold text or numbers"),
        ]
    );
    // Whoever groups the filled rows again meets the same refusal.
    assert_eq!(page["data"]["runs"]["rows"], json!([["a", 1, true, true]]));
}
