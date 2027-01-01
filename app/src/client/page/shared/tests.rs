//! Parts that share rows must show the sums `yardd` shows. The example pages and their figures
//! are those of `yard/src/pages/shared_tests.rs`.

use super::super::check;
use super::*;
use serde_json::{Value, json};

fn written() -> Value {
    json!({ "columns": ["day", "model", "usd"], "rows": [
        ["Mon", "B", 2], ["Sun", null, 0], ["Mon", "A", 1],
        ["Tue", "B", null], ["Tue", "C", 3], [null, "A", 2]
    ] })
}

/// One of each part that can share rows, and the figures it gets.
fn parts() -> Vec<(Value, &'static str)> {
    let models = json!([
        { "id": "model", "title": "Model" },
        { "id": "usd", "title": "Spend", "kind": "number" }
    ]);
    vec![
        (
            json!({ "type": "bar_chart", "id": "days", "of": "runs", "by": "day", "sum": "usd" }),
            "Mon: 3\nSun: 0\nTue: 3",
        ),
        (
            json!({ "type": "bar_chart", "id": "stack", "of": "runs", "by": "day", "sum": "usd", "split": "model" }),
            "Mon | Tue\nB: 2 | 0\nA: 1 | 0\nC: 0 | 3",
        ),
        (
            json!({ "type": "line_chart", "id": "line", "of": "runs", "by": "day", "sum": "usd" }),
            "Mon | Sun | Tue\nusd: 3 | 0 | 3",
        ),
        (
            json!({ "type": "line_chart", "id": "lines", "of": "runs", "by": "day", "sum": "usd", "split": "model" }),
            "Mon | Tue\nB: 2 | 0\nA: 1 | 0\nC: 0 | 3",
        ),
        (
            json!({ "type": "donut_chart", "id": "share", "of": "runs", "by": "model", "sum": "usd" }),
            "A: 3\nC: 3\nB: 2",
        ),
        (
            json!({ "type": "table", "id": "models", "of": "runs", "by": "model", "columns": models }),
            "A | 3\nC | 3\nB | 2",
        ),
        (
            json!({ "type": "table", "id": "rows", "of": "runs", "columns": models, "filter": false }),
            "B | 2\n | 0\nA | 1\nB | \nC | 3\nA | 2",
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

fn filled(runs: Value, parts: Value) -> Page {
    let mut page = page("data", runs, parts);
    page["filled_at"] = json!(1);
    checked(&page).unwrap()
}

fn checked(page: &Value) -> Result<Page, String> {
    check(page.to_string().as_bytes())
}

/// The figures a part draws, one line each; an error alone.
fn figures(part: &Part) -> String {
    let join = |values: Vec<String>| values.join(" | ");
    let bars = |bars: &[Bar]| -> Vec<String> {
        bars.iter()
            .map(|b| format!("{}: {}", b.name, b.value))
            .collect()
    };
    let lines = match part {
        Part::BarChart { error: Some(e), .. }
        | Part::LineChart { error: Some(e), .. }
        | Part::DonutChart { error: Some(e), .. }
        | Part::Table { error: Some(e), .. }
        | Part::Stats { error: Some(e), .. } => vec![format!("error: {e}")],
        Part::BarChart {
            bars: Some(shown), ..
        }
        | Part::DonutChart {
            slices: Some(shown),
            ..
        } => bars(shown),
        Part::BarChart {
            labels: Some(labels),
            series: Some(series),
            ..
        }
        | Part::LineChart {
            labels: Some(labels),
            series: Some(series),
            ..
        } => {
            let line = |s: &Series| {
                let values = s.values.iter().map(f64::to_string).collect();
                format!("{}: {}", s.name, join(values))
            };
            let first = join(labels.clone());
            std::iter::once(first)
                .chain(series.iter().map(line))
                .collect()
        }
        Part::Table {
            rows: Some(rows), ..
        } => rows
            .iter()
            .map(|row| match row {
                Row::Array(cells) => join(
                    cells
                        .iter()
                        .map(|cell| match cell {
                            Cell::String(text) => text.clone(),
                            Cell::Number(number) => number.to_string(),
                            Cell::Bool(yes) => yes.to_string(),
                            Cell::Null(()) => String::new(),
                        })
                        .collect(),
                ),
                Row::Object(_) => "object".into(),
            })
            .collect(),
        Part::Stats {
            items: Some(items), ..
        } => items
            .iter()
            .map(|item| match &item.value {
                Figure::Number(n) => format!("{}: {n}", item.label),
                Figure::Text(t) => format!("{}: {t}", item.label),
                Figure::Query(_) | Figure::Shared(_) => "not filled".into(),
            })
            .collect(),
        _ => vec!["not filled".into()],
    };
    lines.join("\n")
}

#[test]
fn each_part_gets_the_services_groups_on_written_and_filled_pages() {
    for (part, expected) in parts() {
        let by_hand = checked(&page("data", written(), json!([part]))).unwrap();
        assert_eq!(figures(&by_hand.parts[0]), expected, "{part}");
        let nested = json!([
            { "type": "fold", "id": "f", "title": "F", "parts": [part] },
            { "type": "timeline", "items": [{ "when": "Mon", "title": "E", "parts": [part] }] }
        ]);
        let nested = filled(written(), nested);
        let [
            Part::Fold { parts, .. },
            Part::Timeline {
                items: Some(items), ..
            },
        ] = &nested.parts[..]
        else {
            panic!("{nested:?}");
        };
        assert_eq!(figures(&parts[0]), expected, "{part}");
        assert_eq!(figures(&items[0].parts[0]), expected, "{part}");
        // A page whose query has not run yet says so, as one with `from` does.
        let asked = checked(&page("queries", json!("SELECT 1"), json!([part]))).unwrap();
        assert_eq!(figures(&asked.parts[0]), "not filled", "{part}");
    }
    let none = filled(
        json!({ "columns": ["usd"], "rows": [] }),
        json!([parts()[7].0]),
    );
    assert_eq!(figures(&none.parts[0]), "All: 0");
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
    for (part, reason) in [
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
        (with(&bar, "error", json!("no")), "only a filled part"),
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
    ] {
        let refused = checked(&page("queries", json!("SELECT 1"), json!([part]))).unwrap_err();
        assert!(refused.contains(reason), "{part}: {refused}");
    }
}

#[test]
fn rows_over_a_limit_or_of_a_wrong_type_refuse_a_written_page_and_fail_a_filled_part() {
    let rows = |columns: Value, rows: Value| json!({ "columns": columns, "rows": rows });
    let bar = json!({ "type": "bar_chart", "id": "b", "of": "runs", "by": "t", "sum": "n" });
    let split = json!({ "type": "bar_chart", "id": "b", "of": "runs", "by": "t", "sum": "n", "split": "s" });
    let donut = json!({ "type": "donut_chart", "id": "b", "of": "runs", "by": "t", "sum": "n" });
    let stat = json!({ "type": "stats", "items": [{ "label": "n", "value": { "of": "runs", "sum": "n" } }] });
    let wide = |count: usize| -> Value { (0..count).map(|n| json!(format!("c{n}"))).collect() };
    let names = |count: usize| -> Value { (0..count).map(|n| json!([n.to_string(), 1])).collect() };
    let splits =
        |count: usize| -> Value { (0..count).map(|n| json!(["a", 1, n.to_string()])).collect() };
    let two = json!(["t", "n"]);
    let three = json!(["t", "n", "s"]);
    let mut sixteen = wide(16);
    sixteen[0] = json!("n");
    for (part, good) in [
        (&bar, rows(two.clone(), names(64))),
        (&split, rows(three.clone(), splits(8))),
        (&donut, rows(two.clone(), names(8))),
        (&stat, rows(two.clone(), names(2000))),
        (&stat, rows(sixteen, json!([]))),
    ] {
        checked(&page("data", good, json!([part]))).unwrap();
    }
    for (bad, reason) in [
        (rows(two.clone(), names(2001)), "0 to 2000"),
        (rows(wide(17), json!([])), "1 to 16 columns"),
        (rows(json!(["t", "t"]), json!([])), "duplicate column"),
        (rows(two.clone(), json!([["a"]])), "row must match"),
    ] {
        let refused = checked(&page("data", bad, json!([bar]))).unwrap_err();
        assert!(refused.contains(reason), "{reason}: {refused}");
    }
    for (part, bad, reason) in [
        (
            &bar,
            rows(two.clone(), names(65)),
            "chart exceeds 64 points",
        ),
        (
            &split,
            rows(three.clone(), splits(9)),
            "chart exceeds 8 series",
        ),
        (
            &donut,
            rows(two.clone(), names(9)),
            "chart exceeds 8 slices",
        ),
        (&bar, rows(json!(["t"]), json!([["a"]])), "missing column n"),
        (
            &bar,
            rows(two.clone(), json!([[1, 1]])),
            "column t must hold text",
        ),
        (
            &bar,
            rows(two.clone(), json!([["a", "1"]])),
            "column n must hold numbers",
        ),
        (
            &donut,
            rows(two.clone(), json!([["a", -1]])),
            "slice value must be finite and nonnegative",
        ),
        (
            &split,
            rows(three, json!([["a", -1, "x"]])),
            "stacked values must be nonnegative",
        ),
        (
            &bar,
            rows(two.clone(), json!([["a", 1e308], ["a", 1e308]])),
            "a sum is not a finite number",
        ),
    ] {
        let refused = checked(&page("data", bad.clone(), json!([part]))).unwrap_err();
        assert_eq!(refused, format!("parts[0]: {reason}"));
        let drawn = filled(bad, json!([part]));
        assert_eq!(figures(&drawn.parts[0]), format!("error: {reason}"));
    }
    let mut twice = page("data", rows(two, names(1)), json!([bar]));
    twice["queries"] = json!({ "runs": "SELECT 1" });
    assert_eq!(
        checked(&twice).unwrap_err(),
        "data.runs: name is also a query"
    );
}

#[test]
fn a_filled_page_fails_only_the_parts_whose_rows_or_columns_are_wrong() {
    // `true` stands where a query gave a BLOB or an infinity.
    let rows = json!({ "columns": ["t", "n", "bytes"], "rows": [["a", 1, true]] });
    let bar = |by: &str, sum: &str| json!({ "type": "bar_chart", "id": format!("{by}-{sum}"), "of": "runs", "by": by, "sum": sum });
    let gone = json!({ "label": "x", "value": { "of": "gone", "sum": "n" } });
    let page = filled(
        rows,
        json!([
            bar("t", "n"),
            bar("t", "bytes"),
            bar("bytes", "n"),
            { "type": "table", "id": "list", "of": "runs", "columns": [{ "id": "bytes", "title": "C" }] },
            { "type": "stats", "items": [gone], "error": "no such table: runs" },
            { "type": "stats", "items": [gone] },
            // Filling takes the items of a part whose own query failed.
            { "type": "stats", "filter": false, "error": "query returned no rows" },
            { "type": "stats", "items": [
                { "label": "Own", "value": "opus" },
                { "label": "Sum", "value": { "of": "runs", "sum": "n" } }
            ] }
        ]),
    );
    let shown: Vec<String> = page.parts.iter().map(figures).collect();
    assert_eq!(
        shown,
        [
            "a: 1",
            "error: column bytes must hold numbers",
            "error: column bytes must hold text",
            "error: column bytes must hold text or numbers",
            "error: no such table: runs",
            "error: of names no query or data: gone",
            "error: query returned no rows",
            "Own: opus\nSum: 1",
        ]
    );
}

fn hold(of: &str, column: &str, value: &str) -> Hold {
    Hold {
        of: of.into(),
        column: column.into(),
        value: value.into(),
    }
}

#[test]
fn holds_sum_the_matching_rows_of_every_part_but_those_that_group_by_the_held_column() {
    let unchanged = "unchanged";
    let day = hold("runs", "day", "Mon");
    let model = hold("runs", "model", "C");
    // What each of `parts` shows with the day held, then with the model, then with both.
    let expected = [
        [
            unchanged,
            "Mon: 0\nSun: 0\nTue: 3",
            "Mon: 0\nSun: 0\nTue: 3",
        ],
        [unchanged, unchanged, unchanged],
        [
            unchanged,
            "Mon | Sun | Tue\nusd: 0 | 0 | 3",
            "Mon | Sun | Tue\nusd: 0 | 0 | 3",
        ],
        [unchanged, unchanged, unchanged],
        ["A: 1\nC: 0\nB: 2", unchanged, "A: 1\nC: 0\nB: 2"],
        ["B | 2\nA | 1", unchanged, "B | 2\nA | 1"],
        [unchanged, unchanged, unchanged],
        ["All: 3", "All: 3", "All: 0"],
    ];
    let given: Vec<Value> = parts().into_iter().map(|(part, _)| part).collect();
    let page = filled(written(), json!(given));
    for (part, expected) in page.parts.iter().zip(expected) {
        let held = [
            vec![day.clone()],
            vec![model.clone()],
            vec![day.clone(), model.clone()],
        ];
        for (holds, expected) in held.iter().zip(expected) {
            let held = page.held(part, holds);
            let seen = held.as_ref().map_or(unchanged.into(), figures);
            assert_eq!(seen, expected, "{part:?} with {holds:?}");
        }
    }
}

#[test]
fn holds_stay_within_their_rows_and_fail_only_a_part_they_make_undrawable() {
    let table = json!([{ "id": "usd", "title": "Spend", "kind": "number" }]);
    let mut given = json!({ "v": 1, "title": "T", "filled_at": 1,
        "data": { "runs": written(), "debts": { "columns": ["day", "who", "usd"], "rows": [
            ["Mon", "A", -2], ["Tue", "A", 3]
        ] } },
        "parts": [
            { "type": "stats", "items": [
                { "label": "Runs", "value": { "of": "runs", "sum": "usd" } },
                { "label": "Debts", "value": { "of": "debts", "sum": "usd" } }
            ] },
            { "type": "table", "id": "rows", "of": "debts", "columns": table },
            { "type": "donut_chart", "id": "who", "of": "debts", "by": "who", "sum": "usd" }
        ]
    });
    let page = checked(&given).unwrap();
    let seen = |hold: Hold| -> Vec<String> {
        let held = page
            .parts
            .iter()
            .map(|part| page.held(part, std::slice::from_ref(&hold)));
        held.map(|part| part.as_ref().map_or("unchanged".into(), figures))
            .collect()
    };
    assert_eq!(
        seen(hold("runs", "day", "Mon")),
        ["Runs: 3\nDebts: 1", "unchanged", "unchanged"]
    );
    assert_eq!(
        seen(hold("debts", "day", "Mon")),
        [
            "Runs: 8\nDebts: -2",
            "-2",
            "error: slice value must be finite and nonnegative"
        ]
    );
    assert_eq!(
        seen(hold("debts", "day", "Sun")),
        ["Runs: 8\nDebts: 0", "", "A: 0"]
    );

    assert!(page.has(&hold("debts", "day", "Mon")));
    assert!(!page.has(&hold("debts", "day", "Sun")));
    given["data"]["debts"]["rows"] = json!([["Tue", "A", 3]]);
    assert!(!checked(&given).unwrap().has(&hold("debts", "day", "Mon")));
}
