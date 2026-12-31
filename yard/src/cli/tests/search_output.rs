use super::*;
use crate::StoreConfig;

#[test]
fn short_ticket_keeps_json_and_shows_wait_and_activity() {
    let world = World::new("short-ticket-output");
    let mut ticket = crate::store::testing::new_ticket("short subject", &[]);
    ticket.body = "private body marker".to_string();
    let id = world.store.new_ticket(&ticket).unwrap().id;
    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    world
        .store
        .wait_set(
            id,
            &crate::store::Waiting::new(crate::store::Reason::LaneCap).detail("lanes are full"),
        )
        .unwrap();
    let waiting = world
        .yard(&["ticket", "show", &id.to_string(), "--short"])
        .unwrap();
    assert!(waiting.text.contains("lanes are full"), "{}", waiting.text);
    world
        .store
        .append_event(id, "ticket.edited", &json!({"revision": 2}))
        .unwrap();
    world
        .store
        .append_event(
            id,
            "parked",
            &json!({"step":"wait_ci", "reason":"ci_failed", "seen":"checks failed", "logs":[]}),
        )
        .unwrap();
    let id = id.to_string();
    let full = world.yard(&["ticket", "show", &id]).unwrap();
    let short = world.yard(&["ticket", "show", &id, "--short"]).unwrap();
    assert_eq!(short.value, full.value);
    assert!(short.text.contains("ticket.edited"), "{}", short.text);
    assert!(short.text.contains("full ticket:"), "{}", short.text);
    assert!(full.text.contains("private body marker"));
    assert!(!short.text.contains("private body marker"));
    assert!(short.text.contains("last ticket edit:"));
    assert!(short.text.contains("last stop: ci_failed"));
    assert!(short.text.contains("checks failed"));
    assert!(short.text.contains("park taken by:"));
}

#[test]
fn query_bounds_text_but_not_json_and_full_restores_it() {
    let world = World::new("short-query-output");
    let sql = format!("SELECT '{}' AS text", "é".repeat(300));
    let short = world.yard(&["query", &sql]).unwrap();
    let full = world.yard(&["query", &sql, "--full"]).unwrap();
    assert_eq!(short.value, full.value);
    assert!(short.text.contains("bytes from cells"), "{}", short.text);
    assert!(short.text.ends_with("use --full"));
    assert!(full.text.contains(&"é".repeat(300)));
    let many =
        "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<500) SELECT x FROM n";
    let output = world.yard(&["query", many]).unwrap();
    let full = world.yard(&["query", many, "--full"]).unwrap();
    assert_eq!(output.value, full.value);
    // Long rows exercise the total budget even when no individual cell is cut.
    let long = "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<200) SELECT printf('%050d', x) FROM n";
    let output = world.yard(&["query", long]).unwrap();
    assert!(
        output.text.contains("returned rows left out"),
        "{}",
        output.text
    );
    assert!(output.text.len() < 4200);
    let full = world.yard(&["query", long, "--full"]).unwrap();
    assert_eq!(output.value, full.value);
    for n in 1..=200 {
        let row = format!("{n:050}");
        assert!(full.text.lines().any(|line| line == row), "missing row {n}");
    }
    assert!(
        !full.text.contains("returned rows left out"),
        "{}",
        full.text
    );
}
