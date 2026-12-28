//! The fake GitHub's issues (t-988): filed, read, edited and listed, their
//! comments and labels, which pull requests share, and the milestones an
//! issue is filed under. No issue is there until yardd files one, so the
//! issue sync finds none of its own.
//! Edit it for: what the server answers about issues, comments, labels and
//! milestones.

use serde_json::{Value, json};

use super::{Answer, Request, State, not_found, now};

pub fn route(state: &mut State, request: &Request, rest: &[&str]) -> Answer {
    let method = request.method.as_str();
    match (method, rest) {
        ("GET", ["issues"]) => (200, page(request, state.issues.clone())),
        ("POST", ["issues"]) => file(state, &request.body),
        ("GET", ["issues", "comments"]) => {
            let comments = state.comments.values().flatten().cloned().collect();
            (200, page(request, comments))
        }
        ("GET", ["issues", "comments", id]) => match comment_at(state, id) {
            Some((number, at)) => (200, state.comments[&number][at].clone()),
            None => not_found(&request.path),
        },
        ("PATCH", ["issues", "comments", id]) => match comment_at(state, id) {
            Some((number, at)) => {
                let comment = &mut state.comments.get_mut(&number).unwrap()[at];
                comment["body"] = request.body["body"].clone();
                comment["updated_at"] = json!(now());
                (200, comment.clone())
            }
            None => not_found(&request.path),
        },
        ("GET", ["issues", number]) => match issue_at(state, number) {
            Some(at) => (200, state.issues[at].clone()),
            None => not_found(&request.path),
        },
        ("PATCH", ["issues", number]) => match issue_at(state, number) {
            Some(at) => {
                let issue = &mut state.issues[at];
                for field in ["title", "body", "state", "state_reason", "milestone"] {
                    if let Some(value) = request.body.get(field) {
                        issue[field] = value.clone();
                    }
                }
                issue["updated_at"] = json!(now());
                (200, issue.clone())
            }
            None => not_found(&request.path),
        },
        ("GET", ["issues", number, "comments"]) => {
            let number = number.parse().unwrap_or(0);
            let comments = state.comments.get(&number).cloned().unwrap_or_default();
            (200, page(request, comments))
        }
        ("POST", ["issues", number, "comments"]) => {
            let number = number.parse().unwrap_or(0);
            let comment = json!({
                "id": state.id(),
                "body": request.body["body"],
                "user": { "login": login(request.app) },
                "created_at": now(),
                "updated_at": now(),
            });
            state
                .comments
                .entry(number)
                .or_default()
                .push(comment.clone());
            (201, comment)
        }
        ("GET", ["issues", number, "labels"]) => {
            let number = number.parse().unwrap_or(0);
            (200, labels(state, number))
        }
        ("POST", ["issues", number, "labels"]) => {
            let number = number.parse().unwrap_or(0);
            let added = request.body["labels"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let held = state.labels.entry(number).or_default();
            for label in added.iter().filter_map(Value::as_str) {
                if !held.iter().any(|name| name == label) {
                    held.push(label.to_string());
                }
            }
            sync_labels(state, number);
            (200, labels(state, number))
        }
        ("DELETE", ["issues", number, "labels", name]) => {
            let number = number.parse().unwrap_or(0);
            let held = state.labels.entry(number).or_default();
            let before = held.len();
            held.retain(|label| label != name);
            let gone = held.len() < before;
            sync_labels(state, number);
            match gone {
                true => (200, labels(state, number)),
                false => not_found(&request.path),
            }
        }
        ("GET", ["milestones"]) => (200, page(request, state.milestones.clone())),
        ("POST", ["milestones"]) => {
            let milestone = json!({
                "number": state.milestones.len() + 1,
                "title": request.body["title"],
                "state": "open",
            });
            state.milestones.push(milestone.clone());
            (201, milestone)
        }
        _ => not_found(&request.path),
    }
}

/// The login an App's comments carry: its installation's slug as a bot.
pub fn login(app: Option<u64>) -> &'static str {
    match app {
        Some(2) => "yard-reviewer[bot]",
        _ => "yard-agents[bot]",
    }
}

/// `items` on the page the query asks for, 100 or its `per_page` a page.
fn page(request: &Request, items: Vec<Value>) -> Value {
    let size: usize = request
        .query
        .get("per_page")
        .and_then(|n| n.parse().ok())
        .unwrap_or(30)
        .max(1);
    let page: usize = request
        .query
        .get("page")
        .and_then(|n| n.parse().ok())
        .unwrap_or(1)
        .max(1);
    Value::Array(
        items
            .into_iter()
            .skip((page - 1) * size)
            .take(size)
            .collect(),
    )
}

pub fn file(state: &mut State, body: &Value) -> Answer {
    let number = state.number();
    let labels: Vec<String> = body["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    state.labels.insert(number, labels);
    let issue = json!({
        "number": number,
        "title": body["title"],
        "body": body["body"],
        "state": "open",
        "labels": [],
        "milestone": Value::Null,
        "user": { "login": "yard-agents[bot]" },
        "closed_by": Value::Null,
        "updated_at": now(),
    });
    state.issues.push(issue);
    sync_labels(state, number);
    let at = state.issues.len() - 1;
    (201, state.issues[at].clone())
}

fn issue_at(state: &State, number: &str) -> Option<usize> {
    let number: i64 = number.parse().ok()?;
    state
        .issues
        .iter()
        .position(|issue| issue["number"] == number)
}

fn comment_at(state: &State, id: &str) -> Option<(i64, usize)> {
    let id: i64 = id.parse().ok()?;
    state.comments.iter().find_map(|(number, comments)| {
        let at = comments.iter().position(|comment| comment["id"] == id)?;
        Some((*number, at))
    })
}

fn labels(state: &State, number: i64) -> Value {
    let names = state.labels.get(&number).cloned().unwrap_or_default();
    Value::Array(
        names
            .into_iter()
            .map(|name| json!({ "name": name }))
            .collect(),
    )
}

/// Copy an issue's labels into its listed form.
fn sync_labels(state: &mut State, number: i64) {
    let shown = labels(state, number);
    if let Some(issue) = state
        .issues
        .iter_mut()
        .find(|issue| issue["number"] == number)
    {
        issue["labels"] = shown;
    }
}
