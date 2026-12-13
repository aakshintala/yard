//! `GET /api/topics` in started order. The console's fixture holds every thread; as the page
//! does in fixtures mode, the fake applies the query itself.

use serde_json::Value;

pub const THREADS: &str = fixture!("threads.json");
pub const TOPICS: &str = fixture!("topics.json");

/// `?role=<name>`: the role's open threads with the owner, newest last post first, as the
/// page's fixtures mode filters `topics.json`.
fn with_role(role: &str) -> String {
    let all: Value = serde_json::from_str(TOPICS).expect("the fixture is JSON");
    let mut rows: Vec<Value> = all["topics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["state"] == "open" && (t["from"] == role || t["to"] == role))
        .cloned()
        .collect();
    rows.sort_by_key(|t| std::cmp::Reverse(t["last_at"].as_i64()));
    serde_json::json!({"topics": rows, "next_before": null}).to_string()
}

/// Direct: no piece of work, and the owner and one role its only members.
fn direct(t: &Value) -> bool {
    let members = t["members"].as_array().map_or(0, Vec::len);
    t["work"].is_null() && members == 2 && t["members"].as_array().is_some_and(|m| m.contains(&"owner".into()))
}

/// The page `query` gives over `threads`, the `topics` of a `GET /api/topics` answer.
pub fn page(threads: &str, query: &str) -> String {
    let all: Value = serde_json::from_str(threads).expect("the fixture is JSON");
    let mut work = None;
    let mut general = false;
    let mut before = i64::MAX;
    for pair in query.split('&') {
        match pair.split_once('=') {
            Some(("work", slug)) => work = Some(slug.to_owned()),
            Some(("general", "1")) => general = true,
            Some(("before", id)) => before = id.parse().unwrap_or(i64::MAX),
            _ => {}
        }
    }
    let mut rows: Vec<Value> = all["topics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| match &work {
            Some(slug) => t["work"].as_str() == Some(slug),
            None => general && !direct(t) && t["work"].is_null(),
        })
        .filter(|t| t["id"].as_i64().unwrap_or(0) < before)
        .cloned()
        .collect();
    rows.sort_by_key(|t| t["id"].as_i64());
    let start = rows.len().saturating_sub(30);
    let next = (start > 0).then(|| rows[start]["id"].clone());
    let rows = rows.split_off(start);
    serde_json::json!({"topics": rows, "next_before": next}).to_string()
}

pub fn serve(path: &str) -> Option<&'static str> {
    let query = path.strip_prefix("/api/topics?")?;
    if let Some(role) = query.strip_prefix("role=") {
        return Some(Box::leak(with_role(role).into_boxed_str()));
    }
    query
        .contains("order=started")
        .then(|| &*Box::leak(page(THREADS, query).into_boxed_str()))
}
