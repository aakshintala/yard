//! Live page figures must not mislead or disclose another caller's records.

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::store::Store;
use crate::testing::TempDir;
use crate::types::Timestamp;
use std::sync::Arc;

fn fill(page: &Page, store: &Store) -> serde_json::Value {
    super::fill(page, store).unwrap()
}

fn disk() -> (TempDir, Store) {
    let dir = TempDir::new("pages", "fill");
    let store = Store::open(
        &dir.join("yard.db"),
        Arc::new(FakeClock::new(Timestamp(1234))),
    )
    .unwrap();
    (dir, store)
}

#[test]
fn stats_trends_check_fill_and_isolate_errors() {
    let (_dir, store) = disk();
    let page = parse(br#"{"v":1,"title":"trends","queries":{"q":"SELECT 2 AS n UNION ALL SELECT 4","empty":"SELECT 1 AS n WHERE 0","null":"SELECT NULL AS n","many":"SELECT x AS n FROM (WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<65) SELECT x FROM n)","bad":"SELECT * FROM tokens"},"parts":[{"type":"stats","items":[{"label":"written","value":4,"trend":[1,4]}]},{"type":"stats","items":[{"label":"query","value":4,"trend":{"query":"q","column":"n"}}]},{"type":"stats","items":[{"label":"empty","value":1,"trend":{"query":"empty","column":"n"}}]},{"type":"stats","items":[{"label":"null","value":1,"trend":{"query":"null","column":"n"}}]},{"type":"stats","items":[{"label":"large","value":1,"trend":{"query":"many","column":"n"}}]},{"type":"stats","items":[{"label":"missing","value":1,"trend":{"query":"q","column":"missing"}}]},{"type":"stats","items":[{"label":"bad","value":1,"trend":{"query":"bad","column":"n"}}]}]}"#).unwrap();
    let text = plain_text(&page).unwrap();
    assert!(text.contains("Trend: 1 to 4"));
    assert!(text.contains("Trend filled by query: q"));
    let result = fill(&page, &store);
    assert_eq!(
        result["parts"][0]["items"][0]["trend"],
        serde_json::json!([1.0, 4.0])
    );
    assert_eq!(
        result["parts"][1]["items"][0]["trend"],
        serde_json::json!([2, 4])
    );
    assert_eq!(
        result["parts"][2]["items"][0]["trend"],
        serde_json::json!([])
    );
    for i in 3..7 {
        assert!(result["parts"][i]["error"].is_string(), "{result}");
    }
    let vals = vec![1; 65];
    let bad = serde_json::json!({"v":1,"title":"x","parts":[{"type":"stats","items":[{"label":"x","value":1,"trend":vals}]}]});
    assert!(parse(bad.to_string().as_bytes()).is_err());
}

#[test]
fn empty_part_survives_filling_when_another_part_fails() {
    let (_dir, store) = disk();
    let page = parse(br#"{"v":1,"title":"Report","queries":{"q":"SELECT 1 AS n"},"parts":[{"type":"empty","title":"No runs","text":"Try later"},{"type":"bar_chart","id":"chart","from":{"query":"q","name":"missing","value":"n"}}]}"#).unwrap();
    let filled = fill(&page, &store);
    assert_eq!(filled["parts"][0]["title"], "No runs");
    assert_eq!(filled["parts"][0]["text"], "Try later");
    assert!(
        filled["parts"][1]["error"]
            .as_str()
            .unwrap()
            .contains("missing column")
    );
}

/// The instant [`at_noon`] and [`spent`] take for now, so no test spans a real midnight.
const NOON: &str = "'2026-12-10 12:00:00'";

/// A page of `json` whose queries read [`NOON`] where they would read SQLite's clock.
fn at_noon(json: &str) -> Page {
    assert!(json.contains("'now'"), "{json}");
    parse(json.replace("'now'", NOON).as_bytes()).unwrap()
}

/// Builds by model A as of [`NOON`]: $2.50 and one with no cost today, $1.25 yesterday, and $99 eight days ago.
fn spent(conn: &rusqlite::Connection) {
    conn.execute_batch(&format!(
        "INSERT INTO jobs(kind,key,started_at,ended_at,model,cost_usd,caller) VALUES
         ('build','a',1,unixepoch({NOON})*1000,'A',2.5,'test'),
         ('build','b',1,unixepoch({NOON},'-1 day')*1000,'A',1.25,'test'),
         ('build','c',1,unixepoch({NOON})*1000,'A',NULL,'test'),
         ('build','d',1,unixepoch({NOON},'-8 days')*1000,'A',99,'test');"
    ))
    .unwrap();
}

/// A dashboard that states a wrong or unlabelled cost misleads the owner on spend.
#[test]
fn the_spend_dashboard_fills_from_an_empty_store_and_from_a_week_of_runs() {
    let json = crate::briefs::SPEND_PAGE.split("```json\n").nth(1).unwrap();
    let page = at_noon(json.split("\n```").next().unwrap());
    let (dir, store) = disk();
    let values = |page: &serde_json::Value| -> Vec<serde_json::Value> {
        assert_eq!(page["errors"], serde_json::json!({}), "{page}");
        let items = page["parts"][0]["items"].as_array().unwrap();
        items.iter().map(|i| i["value"].clone()).collect()
    };
    assert_eq!(
        serde_json::json!(values(&fill(&page, &store))),
        serde_json::json!([0.0, 0.0, "No merges", 0])
    );

    let conn = rusqlite::Connection::open(dir.join("yard.db")).unwrap();
    spent(&conn);
    conn.execute_batch(&format!(
        "INSERT INTO jobs(kind,key,started_at,ended_at,model,cost_usd,caller)
         VALUES ('review','two',unixepoch({NOON},'-1 day')*1000,unixepoch({NOON},'-1 day')*1000,'B',0.5,'test');"
    ))
    .unwrap();
    let ticket = crate::store::testing::ticket(&store, "merged", &[]).id;
    conn.execute(
        &format!(
            "INSERT INTO events (ticket_id, name, payload, at)
             VALUES (?1, 'merge.done', '{{}}', unixepoch({NOON},'-1 day')*1000)"
        ),
        [ticket.0],
    )
    .unwrap();
    conn.execute_batch(
        "INSERT INTO quota_readings(provider,status,left_pct,resets_at,at,source,service,label) VALUES
         ('claude#weekly','healthy',40,5678,1234,'feed','Claude','Weekly');",
    )
    .unwrap();
    let filled = fill(&page, &store);
    assert_eq!(
        serde_json::json!(values(&filled)),
        serde_json::json!([2.5, 1.75 / 7.0, 1.75, 1])
    );
    let rows = filled["data"]["runs"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 9, "a row for each empty day: {rows:?}");
    let sums = |column: usize| {
        let mut sums = Vec::<(&str, f64, f64)>::new();
        for row in rows {
            let Some(name) = row[column].as_str() else {
                continue;
            };
            let (usd, missing) = (row[3].as_f64().unwrap(), row[4].as_f64().unwrap());
            match sums.iter_mut().find(|sum| sum.0 == name) {
                Some(sum) => (sum.1, sum.2) = (sum.1 + usd, sum.2 + missing),
                None => sums.push((name, usd, missing)),
            }
        }
        sums
    };
    let days = sums(0);
    assert_eq!(days.len(), 8);
    assert_eq!((days[6].1, days[6].2), (1.75, 0.0));
    assert_eq!(days[7], ("Today", 2.5, 1.0));
    assert_eq!(sums(1), [("A", 3.75, 1.0), ("B", 0.5, 0.0)]);
    assert_eq!(sums(2), [("build", 3.75, 1.0), ("review", 0.5, 0.0)]);
    assert_eq!(
        filled["parts"][7]["rows"],
        serde_json::json!([
            {"name": "Claude, weekly (old reading)", "percent_left": 40, "resets_at": 5678}
        ])
    );
}

#[test]
fn guide_examples_check_and_spend_fills() {
    let guide = crate::briefs::PAGES_GUIDE;
    assert!(guide.len() <= 8192);
    let examples: Vec<_> = guide
        .split("```json\n")
        .skip(1)
        .map(|s| s.split("\n```").next().unwrap())
        .collect();
    assert_eq!(examples.len(), 2);
    let (_, html) = guide.split_once("```html\n").unwrap();
    let html = html.split("\n```").next().unwrap();
    assert_eq!(super::html::queries(html.as_bytes()).unwrap().len(), 1);
    let pages: Vec<_> = examples
        .iter()
        .map(|s| parse(s.as_bytes()).unwrap())
        .collect();
    let (dir, store) = disk();
    let conn = rusqlite::Connection::open(dir.join("yard.db")).unwrap();
    spent(&conn);
    let filled = fill(&at_noon(examples[0]), &store);
    assert_eq!(filled["filled_at"], 1234);
    assert_eq!(filled["errors"], serde_json::json!({}));
    let rows = filled["data"]["runs"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 7);
    assert_eq!(
        serde_json::json!([rows[4], rows[6]]),
        serde_json::json!([
            ["2026-12-08", null, 0, 0, 0],
            ["2026-12-10", "A", 2.5, 2, 1.0]
        ])
    );
    for page in &pages {
        assert_eq!(super::unlinked(page), None);
    }
}

#[test]
fn with_delete_cannot_change_jobs_when_filling() {
    let (dir, store) = disk();
    let conn = rusqlite::Connection::open(dir.join("yard.db")).unwrap();
    conn.execute_batch(
        "INSERT INTO jobs(kind,key,started_at,caller) VALUES ('build','keep',1234,'test');",
    )
    .unwrap();
    let page = parse(br#"{"v":1,"title":"unsafe","queries":{"q":"WITH x AS (SELECT 1) DELETE FROM jobs"},"parts":[{"type":"table","id":"jobs","columns":[{"id":"n","title":"N"}],"from":{"query":"q"}}]}"#).unwrap();
    let filled = fill(&page, &store);
    assert!(filled["parts"][0]["error"].is_string(), "{filled}");
    let count: i64 = conn
        .query_row("SELECT count(*) FROM jobs WHERE key = 'keep'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn queries_keep_role_views_and_protected_tables() {
    use crate::store::journal_tests::{running, writing};
    let (_dir, store) = disk();
    let a = running(&store, "flywheel", "due:1", None);
    let b = running(&store, "surveyor", "due:2", None);
    let store = writing(store, a, "flywheel");
    store.add_journal("own line", None).unwrap();
    let store = writing(store, b, "surveyor");
    store.add_journal("other line", None).unwrap();
    let store = store.with_caller("flywheel");
    let page = parse(br#"{"v":1,"title":"private","queries":{"journal":"SELECT text FROM journal_own","tokens":"SELECT * FROM tokens","identity":"SELECT * FROM owner_credentials","direct":"SELECT text FROM journal"},"parts":[{"type":"table","id":"journal","columns":[{"id":"text","title":"Text"}],"from":{"query":"journal"}},{"type":"table","id":"tokens","columns":[{"id":"x","title":"X"}],"from":{"query":"tokens"}},{"type":"table","id":"identity","columns":[{"id":"x","title":"X"}],"from":{"query":"identity"}},{"type":"table","id":"direct","columns":[{"id":"text","title":"Text"}],"from":{"query":"direct"}}]}"#).unwrap();
    let filled = fill(&page, &store);
    assert_eq!(
        filled["parts"][0]["rows"],
        serde_json::json!([{"text":"own line"}])
    );
    for n in 1..4 {
        assert!(filled["parts"][n]["error"].is_string(), "{filled}");
    }
    assert!(!filled.to_string().contains("other line"));
}

#[test]
fn slow_and_overlarge_results_fail_alone() {
    let (_dir, store) = disk();
    let page = parse(br#"{"v":1,"title":"limits","queries":{"good":"SELECT 7 AS n","slow":"SELECT sum(x) AS n FROM (WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<100000000) SELECT x FROM n)","many":"SELECT x AS n FROM (WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<501) SELECT x FROM n)"},"parts":[{"type":"stats","items":[{"label":"ok","value":{"query":"good","column":"n"}}]},{"type":"stats","items":[{"label":"slow","value":{"query":"slow","column":"n"}}]},{"type":"stats","items":[{"label":"many","value":{"query":"many","column":"n"}}]}]}"#).unwrap();
    let filled = fill(&page, &store);
    assert_eq!(filled["parts"][0]["items"][0]["value"], 7);
    assert!(
        filled["parts"][1]["error"]
            .as_str()
            .unwrap()
            .contains("stopped")
    );
    assert!(
        filled["parts"][2]["error"]
            .as_str()
            .unwrap()
            .contains("500")
    );
}

#[test]
fn query_results_share_a_page_byte_budget() {
    let (_dir, store) = disk();
    let page = parse(br#"{"v":1,"title":"budget","queries":{"a":"SELECT printf('%0300000d',1) AS v","b":"SELECT printf('%0300000d',2) AS v","c":"SELECT 7 AS v","d":"SELECT printf('%0600000d',3) AS v"},"parts":[{"type":"stats","items":[{"label":"first","value":{"query":"a","column":"v"}}]},{"type":"stats","items":[{"label":"second","value":{"query":"b","column":"v"}}]},{"type":"stats","items":[{"label":"later","value":{"query":"c","column":"v"}}]},{"type":"stats","items":[{"label":"large","value":{"query":"d","column":"v"}}]}]}"#).unwrap();
    let filled = fill(&page, &store);
    assert_eq!(
        filled["parts"][0]["items"][0]["value"]
            .as_str()
            .unwrap()
            .len(),
        300_000
    );
    for index in [1, 3] {
        assert!(
            filled["parts"][index]["error"]
                .as_str()
                .unwrap()
                .contains("512 KiB")
        );
    }
    assert_eq!(filled["parts"][2]["items"][0]["value"], 7);
}

#[test]
fn line_chart_and_timeline_fill_from_columns() {
    let (_dir, store) = disk();
    let page = parse(br#"{"v":1,"title":"charts","queries":{"q":"SELECT 'Monday' AS label, 2 AS n, 'started' AS title"},"parts":[{"type":"line_chart","id":"line","from":{"query":"q","label":"label","series":[{"name":"Runs","column":"n"}]}},{"type":"timeline","from":{"query":"q","when":"label","title":"title"}}]}"#).unwrap();
    let filled = fill(&page, &store);
    assert_eq!(filled["parts"][0]["labels"], serde_json::json!(["Monday"]));
    assert_eq!(
        filled["parts"][0]["series"],
        serde_json::json!([{"name":"Runs","values":[2]}])
    );
    assert_eq!(
        filled["parts"][1]["items"],
        serde_json::json!([{"when":"Monday","title":"started"}])
    );
}

#[test]
fn donut_filling_keeps_good_parts_and_refuses_bad_figures() {
    let (_dir, store) = disk();
    let page = parse(br#"{"v":1,"title":"test","queries":{"good":"SELECT 'used' AS n, 3 AS v","empty":"SELECT 'x' AS n, 0 AS v WHERE 0","negative":"SELECT 'x' AS n, -1 AS v","many":"SELECT 'x' AS n, 1 AS v FROM (SELECT 1 UNION ALL SELECT 1 UNION ALL SELECT 1 UNION ALL SELECT 1 UNION ALL SELECT 1 UNION ALL SELECT 1 UNION ALL SELECT 1 UNION ALL SELECT 1 UNION ALL SELECT 1)","bad":"SELECT * FROM tokens"},"parts":[{"type":"donut_chart","id":"ok","from":{"query":"good","name":"n","value":"v"}},{"type":"donut_chart","id":"empty","from":{"query":"empty","name":"n","value":"v"}},{"type":"donut_chart","id":"negative","from":{"query":"negative","name":"n","value":"v"}},{"type":"donut_chart","id":"many","from":{"query":"many","name":"n","value":"v"}},{"type":"donut_chart","id":"missing","from":{"query":"good","name":"missing","value":"v"}},{"type":"donut_chart","id":"bad","from":{"query":"bad","name":"n","value":"v"}},{"type":"text","text":"still here"}]}"#).unwrap();
    let filled = fill(&page, &store);
    assert_eq!(
        filled["parts"][0]["slices"],
        serde_json::json!([{"name":"used","value":3}])
    );
    assert_eq!(filled["parts"][1]["slices"], serde_json::json!([]));
    for n in 2..6 {
        assert!(filled["parts"][n]["error"].is_string(), "{filled}");
    }
    assert_eq!(filled["parts"][6]["text"], "still here");

    let eight = serde_json::json!({"v":1,"title":"test",
        "queries":{"q":"SELECT 'x' AS n, 1 AS v UNION ALL SELECT 'x', 1 UNION ALL SELECT 'x', 1 UNION ALL SELECT 'x', 1 UNION ALL SELECT 'x', 1 UNION ALL SELECT 'x', 1 UNION ALL SELECT 'x', 1 UNION ALL SELECT 'x', 1"},
        "parts":[{"type":"donut_chart","id":"eight","from":{"query":"q","name":"n","value":"v"}}]});
    let page = parse(eight.to_string().as_bytes()).unwrap();
    assert_eq!(
        fill(&page, &store)["parts"][0]["slices"],
        serde_json::json!([
            {"name":"x","value":1},{"name":"x","value":1},{"name":"x","value":1},{"name":"x","value":1},
            {"name":"x","value":1},{"name":"x","value":1},{"name":"x","value":1},{"name":"x","value":1}
        ])
    );
}

#[test]
fn stacked_queries_fill_and_fail_in_their_own_part() {
    let (_dir, store) = disk();
    let page = parse(br#"{"v":1,"title":"charts","queries":{"q":"SELECT 'Monday' AS day, 2 AS a, 3 AS b, -1 AS neg","bad":"SELECT * FROM tokens"},"parts":[{"type":"bar_chart","id":"ok","from":{"query":"q","label":"day","series":[{"name":"A","column":"a"},{"name":"B","column":"b"}]}},{"type":"bar_chart","id":"negative","from":{"query":"q","label":"day","series":[{"name":"A","column":"neg"}]}},{"type":"bar_chart","id":"missing","from":{"query":"q","label":"day","series":[{"name":"A","column":"missing"}]}},{"type":"bar_chart","id":"bad","from":{"query":"bad","label":"day","series":[{"name":"A","column":"a"}]}}]}"#).unwrap();
    let filled = fill(&page, &store);
    assert_eq!(filled["parts"][0]["labels"], serde_json::json!(["Monday"]));
    assert_eq!(
        filled["parts"][0]["series"],
        serde_json::json!([{"name":"A","values":[2]},{"name":"B","values":[3]}])
    );
    for i in 1..4 {
        assert!(filled["parts"][i]["error"].is_string(), "{filled}");
    }

    let limits = parse(br#"{"v":1,"title":"limits","queries":{"q64":"SELECT CAST(x AS TEXT) AS day, x AS n FROM (WITH RECURSIVE nums(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM nums WHERE x<64) SELECT x FROM nums)","q65":"SELECT CAST(x AS TEXT) AS day, x AS n FROM (WITH RECURSIVE nums(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM nums WHERE x<65) SELECT x FROM nums)"},"parts":[{"type":"bar_chart","id":"within","from":{"query":"q64","label":"day","series":[{"name":"Runs","column":"n"}]}},{"type":"bar_chart","id":"over","from":{"query":"q65","label":"day","series":[{"name":"Runs","column":"n"}]}}]}"#).unwrap();
    let filled = fill(&limits, &store);
    assert_eq!(filled["parts"][0]["labels"].as_array().unwrap().len(), 64);
    assert_eq!(
        filled["parts"][0]["series"][0]["values"]
            .as_array()
            .unwrap()
            .len(),
        64
    );
    assert_eq!(filled["parts"][1]["error"], "chart exceeds 64 points");
    assert!(filled["parts"][1]["labels"].is_null());
}

#[test]
fn failed_queries_and_wrong_values_do_not_hide_good_parts() {
    let (_dir, store) = disk();
    let page = parse(br#"{"v":1,"title":"test","queries":{"good":"SELECT 'a' AS n, 3 AS v","bad":"SELECT * FROM tokens","empty":"SELECT 1 AS v WHERE 0","null":"SELECT NULL AS v"},"parts":[{"type":"bar_chart","id":"good","from":{"query":"good","name":"n","value":"v"}},{"type":"bar_chart","id":"bad","from":{"query":"bad","name":"n","value":"v"}},{"type":"bar_chart","id":"missing","from":{"query":"good","name":"n","value":"missing"}},{"type":"stats","items":[{"label":"none","value":{"query":"empty","column":"v"}}]},{"type":"bar_chart","id":"null","from":{"query":"null","name":"v","value":"v"}},{"type":"table","id":"table","columns":[{"id":"v","title":"V"}],"from":{"query":"null"}}]}"#).unwrap();
    let filled = fill(&page, &store);
    assert_eq!(
        filled["parts"][0]["bars"],
        serde_json::json!([{"name":"a","value":3}])
    );
    for n in 1..5 {
        assert!(filled["parts"][n]["error"].is_string(), "{filled}");
    }
    assert!(filled["errors"]["bad"].is_string());
    assert_eq!(filled["parts"][5]["rows"], serde_json::json!([{"v":null}]));
}
