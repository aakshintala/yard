//! A table's `pick`: what its check refuses, and that filling never puts a
//! row under the wrong bar or sends installed apps a key they refuse.

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::store::Store;
use crate::testing::TempDir;
use crate::types::Timestamp;
use serde_json::{Value, json};
use std::sync::Arc;

const DAYS: &str = r#"{"type":"bar_chart","id":"days","bars":[{"name":"Thu 24","value":3}]}"#;
const STACKED: &str = r#"{"type":"bar_chart","id":"days","labels":["Thu 24"],"series":[{"name":"Build","values":[3]}]}"#;

/// A page of `chart` and then a table with `source` and `pick`.
fn page(chart: &str, source: &str, pick: &str) -> String {
    format!(
        r#"{{"v":1,"title":"Spend","queries":{{"all":"SELECT 1","by_day":"SELECT 2"}},"parts":[{chart},{}]}}"#,
        table(source, pick)
    )
}

fn table(source: &str, pick: &str) -> String {
    format!(
        r#"{{"type":"table","id":"models","columns":[{{"id":"name","title":"Model"}}],{source},"pick":{pick}}}"#
    )
}

const WRITTEN: &str = r#""rows":[["Opus"]]"#;
const QUERIED: &str = r#""from":{"query":"all"}"#;
const PICK_WRITTEN: &str = r#"{"chart":"days","columns":[{"id":"name","title":"Model"},{"id":"usd","title":"Spend"}],"rows":{"Thu 24":[{"name":"Opus","usd":12.5},["Haiku",1]],"No such bar":[]}}"#;
const PICK_QUERIED: &str =
    r#"{"chart":"days","columns":[{"id":"name","title":"Model"}],"query":"by_day","key":"bar"}"#;

#[test]
fn a_pick_is_accepted_written_or_queried_beside_either_bar_chart() {
    let after = format!(
        r#"{{"v":1,"title":"Spend","parts":[{},{},{DAYS}]}}"#,
        table(WRITTEN, PICK_WRITTEN),
        table(WRITTEN, PICK_WRITTEN).replace("\"models\"", "\"work\"")
    );
    for good in [
        page(DAYS, WRITTEN, PICK_WRITTEN),
        page(STACKED, QUERIED, PICK_QUERIED),
        after,
    ] {
        parse(good.as_bytes()).unwrap_or_else(|e| panic!("{good}: {e:?}"));
    }
    // The plain form is the unpressed table, and names the pick's query.
    let text = |page: String| plain_text(&parse(page.as_bytes()).unwrap()).unwrap();
    assert_eq!(
        text(page(DAYS, WRITTEN, PICK_WRITTEN)),
        "Spend\ndays\nThu 24: 3\nModel\nOpus"
    );
    assert_eq!(
        text(page(DAYS, QUERIED, PICK_QUERIED)),
        "Spend\ndays\nThu 24: 3\nModel\nFilled by query: all\nRows for each bar filled by query: by_day"
    );
}

#[test]
fn a_bad_pick_is_refused_with_its_place_and_reason() {
    let columns = |ids: usize| {
        let list: Vec<Value> = (0..ids)
            .map(|n| json!({"id": format!("c{n}"), "title": "C"}))
            .collect();
        json!({"chart": "days", "columns": list, "rows": {}}).to_string()
    };
    let rows = |rows: Value| {
        json!({"chart":"days","columns":[{"id":"n","title":"N"}],"rows":rows}).to_string()
    };
    let names: serde_json::Map<String, Value> =
        (0..65).map(|n| (format!("b{n}"), json!([]))).collect();
    let line =
        r#"{"type":"line_chart","id":"days","labels":["a"],"series":[{"name":"s","values":[1]}]}"#;
    let nested = format!(r#"{{"type":"fold","id":"f","title":"F","parts":[{DAYS}]}}"#);
    let not_a_chart = "must be the id of a bar_chart in the same list of parts";
    let one_source = "provide query and key, or rows, not both";
    for (chart, source, pick, place, reason) in [
        (line, WRITTEN, PICK_WRITTEN.into(), ".chart", not_a_chart),
        (&nested, WRITTEN, PICK_WRITTEN.into(), ".chart", not_a_chart),
        (
            DAYS,
            WRITTEN,
            columns(0),
            ".columns",
            "must contain 1 to 16 items",
        ),
        (
            DAYS,
            WRITTEN,
            columns(17),
            ".columns",
            "must contain 1 to 16 items",
        ),
        (
            DAYS,
            WRITTEN,
            PICK_WRITTEN.replace("\"usd\",\"title\"", "\"name\",\"title\""),
            ".columns[1].id",
            "duplicate id",
        ),
        (
            DAYS,
            QUERIED,
            PICK_QUERIED.replace(r#","key":"bar""#, ""),
            "",
            one_source,
        ),
        (
            DAYS,
            QUERIED,
            PICK_QUERIED.replace(r#","key":"bar""#, r#","key":"bar","rows":{}"#),
            "",
            one_source,
        ),
        (
            DAYS,
            QUERIED,
            PICK_QUERIED.replace("by_day", "gone"),
            ".query",
            "unknown query",
        ),
        (
            DAYS,
            WRITTEN,
            PICK_QUERIED.into(),
            "",
            "a query needs a table filled with from",
        ),
        (
            DAYS,
            QUERIED,
            PICK_WRITTEN.into(),
            "",
            "rows need a table with written rows",
        ),
        (
            DAYS,
            WRITTEN,
            rows(json!({"a": [[1, 2]]})),
            ".rows.a[0]",
            "row must match columns",
        ),
        (
            DAYS,
            WRITTEN,
            rows(json!({"a": [{"x": 1}]})),
            ".rows.a[0]",
            "unknown column",
        ),
        (
            DAYS,
            WRITTEN,
            rows(json!(names)),
            ".rows",
            "must contain 0 to 64 items",
        ),
        (
            DAYS,
            WRITTEN,
            rows(json!({"a": vec![[1]; 1000], "b": vec![[1]; 1001]})),
            ".rows",
            "at most 2000 rows over all names",
        ),
    ] {
        let refused = parse(page(chart, source, &pick).as_bytes()).unwrap_err();
        let expected = refusal(&format!("parts[1].pick{place}"), reason);
        assert!(refused.contains(&expected), "{expected:?}: {refused:?}");
    }
}

/// A store in a file, since queries run only on one.
fn disk() -> (TempDir, Store) {
    let dir = TempDir::new("pages", "pick");
    let clock = Arc::new(FakeClock::new(Timestamp(1)));
    let store = Store::open(&dir.join("yard.db"), clock).unwrap();
    (dir, store)
}

/// The table of a page filled with `by_day` as the query of its pick.
fn filled(by_day: &str) -> Value {
    let (_dir, store) = disk();
    let page = json!({"v":1,"title":"Spend","queries":{"all":"SELECT 'All' AS name","by_day":by_day},"parts":[
        {"type":"bar_chart","id":"days","bars":[{"name":"Thu 24","value":3}]},
        {"type":"table","id":"models","columns":[{"id":"name","title":"Model"}],"from":{"query":"all"},
         "pick":{"chart":"days","query":"by_day","key":"bar","columns":[
            {"id":"name","title":"Model"},{"id":"usd","title":"Spend","kind":"number"}]}}
    ]});
    let page = parse(page.to_string().as_bytes()).unwrap();
    fill(&page, &store).unwrap()["parts"][1].clone()
}

#[test]
fn a_query_is_grouped_by_its_key_in_its_own_order() {
    let table = filled(
        "SELECT 'Thu 24' AS bar, 'Opus' AS name, 12.5 AS usd UNION ALL SELECT 'Fri 25','Sonnet',2
         UNION ALL SELECT 'Thu 24','Haiku',NULL",
    );
    assert_eq!(table["rows"], json!([{"name":"All"}]));
    let pick = table["pick"].as_object().unwrap();
    assert_eq!(
        pick.keys().collect::<Vec<_>>(),
        ["chart", "columns", "rows"]
    );
    assert_eq!(
        pick["rows"],
        json!({
            "Thu 24": [{"name":"Opus","usd":12.5},{"name":"Haiku","usd":null}],
            "Fri 25": [{"name":"Sonnet","usd":2}],
        })
    );
}

/// A table whose pick fails gives neither its rows nor its pick, so the last
/// figures that replace it are of one time.
#[test]
fn a_pick_that_cannot_fill_fails_its_whole_table() {
    for (by_day, why) in [
        ("SELECT * FROM no_such_table", "no_such_table"),
        ("SELECT 'a' AS name, 1 AS usd", "missing column bar"),
        ("SELECT 'a' AS bar, 'a' AS name", "missing column usd"),
        (
            "SELECT 24 AS bar, 'a' AS name, 1 AS usd",
            "pick key must be text",
        ),
        (
            "SELECT 'a' AS bar, 'a' AS name, 'x' AS usd",
            "expected a finite number",
        ),
        (
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x < 65)
             SELECT 'b' || x AS bar, 'a' AS name, 1 AS usd FROM n",
            "pick exceeds 64 names",
        ),
    ] {
        let table = filled(by_day);
        let error = table["error"].as_str().unwrap();
        assert!(error.contains(why), "{why}: {error}");
        assert!(table.get("pick").is_none(), "{table}");
        assert!(table["rows"].is_null(), "{table}");
    }
}

/// Installed apps refuse a whole page that holds a key they do not know.
#[test]
fn a_table_without_a_pick_fills_without_the_key() {
    let (_dir, store) = disk();
    for source in [WRITTEN, QUERIED] {
        let page = page(DAYS, source, "null").replace("SELECT 1", "SELECT 'Opus' AS name");
        let filled = fill(&parse(page.as_bytes()).unwrap(), &store).unwrap();
        assert!(filled["parts"][1]["rows"].is_array(), "{filled}");
        assert!(filled["parts"][1].get("pick").is_none(), "{filled}");
    }
}

/// A pick is found however deep it is, so no page with one is published.
#[test]
fn a_page_with_a_pick_anywhere_is_not_publishable() {
    let inner = format!("{DAYS},{}", table(WRITTEN, PICK_WRITTEN));
    let fold = format!(r#"{{"type":"fold","id":"f","title":"F","parts":[{inner}]}}"#);
    let timeline =
        format!(r#"{{"type":"timeline","items":[{{"when":"1","title":"T","parts":[{fold}]}}]}}"#);
    for (parts, place) in [
        (inner.as_str(), "parts[1].pick: "),
        (&timeline, "parts[0].items[0].parts[0].parts[1].pick: "),
    ] {
        let page = format!(r#"{{"v":1,"title":"T","parts":[{parts}]}}"#);
        let refused = publishable(&parse(page.as_bytes()).unwrap()).unwrap_err();
        assert!(refused.starts_with(place), "{refused}");
    }
    let plain = format!(r#"{{"v":1,"title":"T","parts":[{DAYS}]}}"#);
    publishable(&parse(plain.as_bytes()).unwrap()).unwrap();
}
