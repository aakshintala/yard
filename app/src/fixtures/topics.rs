//! `GET /api/topics` in started order. The console's fixture holds every thread; as the page
//! does in fixtures mode, the fake applies the query itself.

use serde_json::Value;

pub(crate) const THREADS: &str = fixture!("threads.json");
pub(crate) const TOPICS: &str = fixture!("topics.json");

/// `?role=<name>`: the open threads the role is a member of, newest last post first, as the
/// server filters (a role added by a tag is a member, whoever the root was from and to).
fn subscribers(t: &Value) -> &[Value] {
    t.get("subscribers")
        .or_else(|| t.get("members"))
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn with_role(topics: &str, role: &str) -> String {
    let all: Value = serde_json::from_str(topics).expect("the fixture is JSON");
    let mut rows: Vec<Value> = all["topics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["state"] == "open" && subscribers(t).iter().any(|r| r == role))
        .cloned()
        .collect();
    rows.sort_by_key(|t| std::cmp::Reverse(t["last_at"].as_i64()));
    serde_json::json!({"topics": rows, "next_before": null}).to_string()
}

/// `?state=any&role=<name>`: every thread the role is a member of, open or not, newest last
/// post first, 20 to a page, with their total (D-1424-1).
fn every_with_role(topics: &str, query: &str) -> Option<String> {
    let mut pairs = query.strip_prefix("state=any&role=")?.split('&');
    let role = pairs.next()?;
    let before = pairs
        .find_map(|p| p.strip_prefix("before="))
        .and_then(|id| id.parse().ok())
        .unwrap_or(i64::MAX);
    let all: Value = serde_json::from_str(topics).expect("the fixture is JSON");
    let mut rows: Vec<Value> = all["topics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| subscribers(t).iter().any(|r| r == role))
        .cloned()
        .collect();
    let total = rows.len();
    let last = |t: &Value| t["last_id"].as_i64().unwrap_or(0);
    rows.retain(|t| last(t) < before);
    rows.sort_by_key(|t| std::cmp::Reverse(last(t)));
    let next = (rows.len() > 20).then(|| last(&rows[19]));
    rows.truncate(20);
    Some(serde_json::json!({"topics": rows, "next_before": next, "total": total}).to_string())
}

/// Direct: no piece of work, and the owner and one role its only members.
fn direct(t: &Value) -> bool {
    let members = subscribers(t);
    t["work"].is_null() && members.len() == 2 && members.contains(&"owner".into())
}

/// A thread General leaves out (t-1194, D-1194-1): rooted by yardd, no post by anyone else, and
/// neither an open alert, an open question, park or permission, nor owed to the owner.
fn ended_notice(t: &Value) -> bool {
    let yardd = |v: &Value| v.as_str() == Some("yardd");
    let open = t["state"] == "open";
    let waiting = open
        && matches!(
            t["kind"].as_str(),
            Some("alert" | "question" | "park" | "permission")
        );
    let owed = t["owes"]
        .as_array()
        .is_some_and(|o| o.iter().any(|r| r == "owner"));
    yardd(&t["from"])
        && yardd(&t["last_from"])
        && t["repliers"].as_array().is_none_or(|r| r.iter().all(yardd))
        && !waiting
        && !owed
}

/// The page `query` gives over `threads`, the `topics` of a `GET /api/topics` answer.
pub(crate) fn page(threads: &str, query: &str) -> String {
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
            None => general && !direct(t) && t["work"].is_null() && !ended_notice(t),
        })
        .cloned()
        .collect();
    // Every thread of the list that is unread, and the oldest, as the console gives them across
    // its pages.
    let unread: Vec<i64> = rows
        .iter()
        .filter(|t| t["unread"] == true)
        .filter_map(|t| t["id"].as_i64())
        .collect();
    let unread = serde_json::json!({"count": unread.len(), "oldest": unread.iter().min()});
    rows.retain(|t| t["id"].as_i64().unwrap_or(0) < before);
    rows.sort_by_key(|t| t["id"].as_i64());
    let start = rows.len().saturating_sub(30);
    let next = (start > 0).then(|| rows[start]["id"].clone());
    let rows = rows.split_off(start);
    serde_json::json!({"topics": rows, "next_before": next, "unread": unread}).to_string()
}

pub(crate) fn serve(path: &str) -> Option<&'static str> {
    let query = path.strip_prefix("/api/topics?")?;
    if let Some(body) = every_with_role(TOPICS, query) {
        return Some(Box::leak(body.into_boxed_str()));
    }
    if let Some(role) = query.strip_prefix("role=") {
        return Some(Box::leak(with_role(TOPICS, role).into_boxed_str()));
    }
    query
        .contains("order=started")
        .then(|| &*Box::leak(page(THREADS, query).into_boxed_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_leaves_out_a_yardd_notice_nobody_else_posted_in() {
        let thread = |id: i64, kind: &str, state: &str, last: &str, owes: &[&str]| {
            serde_json::json!({"id": id, "kind": kind, "state": state, "from": "yardd",
                "last_from": last, "owes": owes, "repliers": [], "work": null,
                "subscribers": ["owner", "yardd", "flywheel"]})
        };
        let all = serde_json::json!({"topics": [
            thread(1, "note", "open", "yardd", &[]),
            thread(2, "alert", "closed", "yardd", &[]),
            thread(3, "alert", "open", "yardd", &[]),
            thread(4, "question", "open", "yardd", &["owner"]),
            thread(5, "note", "open", "owner", &[]),
        ]})
        .to_string();
        let got: Value = serde_json::from_str(&page(&all, "general=1&order=started")).unwrap();
        let ids: Vec<i64> = got["topics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, [3, 4, 5]);
    }

    #[test]
    fn a_role_added_by_a_tag_is_a_member_whoever_the_root_was_from_and_to() {
        let topics = serde_json::json!({"topics": [
            {"id": 1, "state": "open", "from": "owner", "to": "flywheel", "members": ["flywheel", "owner", "surveyor"], "last_at": 5},
            {"id": 2, "state": "open", "from": "owner", "to": "flywheel", "members": ["flywheel", "owner"], "last_at": 9},
            {"id": 3, "state": "closed", "from": "owner", "to": "surveyor", "members": ["owner", "surveyor"], "last_at": 7},
        ]})
        .to_string();
        let ids = |role| {
            let page: Value = serde_json::from_str(&with_role(&topics, role)).unwrap();
            page["topics"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["id"].as_i64().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("surveyor"), [1]);
        assert_eq!(ids("flywheel"), [2, 1]);
    }
}
