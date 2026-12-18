//! The fake GitHub's pull requests (t-988): open, find, read, edit, mark
//! ready and squash merge. A PR's head is read from its branch on the bare
//! remote at each call, so a push shows at once; a merge writes one commit
//! with the branch's tree onto main there, as a squash does.
//! Edit it for: what the server answers about pull requests.

use serde_json::{Value, json};

use super::{Answer, Request, State, git, not_found, now};

/// One pull request.
#[derive(Clone, Debug)]
pub struct Pull {
    pub number: i64,
    pub title: String,
    pub body: String,
    /// The branch it is from.
    pub branch: String,
    pub draft: bool,
    pub state: String,
    /// The squash commit on main, once merged.
    pub merged: Option<String>,
    /// The head it was merged at, or its last head when closed.
    pub head_at_end: Option<String>,
}

pub fn route(state: &mut State, request: &Request, rest: &[&str]) -> Answer {
    match (request.method.as_str(), rest) {
        ("GET", []) => list(state, request),
        ("POST", []) => open(state, &request.body),
        ("GET", [number]) => match find(state, number) {
            Some(at) => (200, shown(state, &state.pulls[at])),
            None => not_found(&request.path),
        },
        ("PATCH", [number]) => match find(state, number) {
            Some(at) => {
                let pull = &mut state.pulls[at];
                if let Some(title) = request.body["title"].as_str() {
                    pull.title = title.to_string();
                }
                if let Some(body) = request.body["body"].as_str() {
                    pull.body = body.to_string();
                }
                if request.body["state"] == "closed" && pull.merged.is_none() {
                    pull.state = "closed".to_string();
                }
                let pull = state.pulls[at].clone();
                (200, shown(state, &pull))
            }
            None => not_found(&request.path),
        },
        ("PUT", [number, "merge"]) => match find(state, number) {
            Some(at) => merge(state, at, &request.body),
            None => not_found(&request.path),
        },
        ("GET", [_, "reviews"]) | ("GET", [_, "files"]) | ("GET", [_, "commits"]) => {
            (200, json!([]))
        }
        _ => not_found(&request.path),
    }
}

/// The PR GraphQL's `markPullRequestReadyForReview` names by node id.
pub fn mark_ready(state: &mut State, node_id: &str) -> bool {
    let found = state
        .pulls
        .iter_mut()
        .find(|pull| node_id_of(pull.number) == node_id);
    match found {
        Some(pull) => {
            pull.draft = false;
            true
        }
        None => false,
    }
}

/// The merged PRs whose squash commit is `sha`, as `commits/{sha}/pulls`.
pub fn of_commit(state: &State, sha: &str) -> Value {
    let pulls: Vec<Value> = state
        .pulls
        .iter()
        .filter(|pull| pull.merged.as_deref() == Some(sha))
        .map(|pull| shown(state, pull))
        .collect();
    Value::Array(pulls)
}

fn node_id_of(number: i64) -> String {
    format!("PR_fake{number}")
}

fn find(state: &State, number: &str) -> Option<usize> {
    let number: i64 = number.parse().ok()?;
    state.pulls.iter().position(|pull| pull.number == number)
}

/// `?state=<open|closed|all>&head=<owner>:<branch>`, newest first.
fn list(state: &State, request: &Request) -> Answer {
    let wanted = request.query.get("state").map_or("open", String::as_str);
    let branch = request
        .query
        .get("head")
        .map(|head| head.split_once(':').map_or(head.as_str(), |(_, b)| b));
    let pulls: Vec<Value> = state
        .pulls
        .iter()
        .rev()
        .filter(|pull| branch.is_none_or(|branch| pull.branch == branch))
        .filter(|pull| wanted == "all" || pull.state == wanted)
        .map(|pull| shown(state, pull))
        .collect();
    (200, Value::Array(pulls))
}

fn open(state: &mut State, body: &Value) -> Answer {
    let branch = body["head"].as_str().unwrap_or_default().to_string();
    let branch = branch
        .split_once(':')
        .map_or(branch.clone(), |(_, b)| b.to_string());
    if state.resolve(&branch).is_none() {
        return (422, json!({ "message": format!("no branch {branch}") }));
    }
    if state
        .pulls
        .iter()
        .any(|pull| pull.branch == branch && pull.state == "open")
    {
        return (
            422,
            json!({ "message": "Validation Failed: A pull request already exists" }),
        );
    }
    let pull = Pull {
        number: state.number(),
        title: body["title"].as_str().unwrap_or_default().to_string(),
        body: body["body"].as_str().unwrap_or_default().to_string(),
        branch,
        draft: body["draft"].as_bool().unwrap_or(false),
        state: "open".to_string(),
        merged: None,
        head_at_end: None,
    };
    state.pulls.push(pull.clone());
    (201, shown(state, &pull))
}

/// A PR as GitHub's REST answers give it.
fn shown(state: &State, pull: &Pull) -> Value {
    let head = pull
        .head_at_end
        .clone()
        .or_else(|| state.resolve(&pull.branch))
        .unwrap_or_default();
    let open = pull.state == "open";
    let (mergeable, mergeable_state) = match open {
        true => match standing(state, &head) {
            Standing::Clean => (json!(true), "clean"),
            Standing::Behind => (json!(true), "behind"),
            Standing::Conflict => (json!(false), "dirty"),
        },
        false => (Value::Null, "unknown"),
    };
    let labels: Vec<Value> = state
        .labels
        .get(&pull.number)
        .into_iter()
        .flatten()
        .map(|name| json!({ "name": name }))
        .collect();
    json!({
        "number": pull.number,
        "node_id": node_id_of(pull.number),
        "state": pull.state,
        "title": pull.title,
        "body": pull.body,
        "draft": pull.draft,
        "merged": pull.merged.is_some(),
        "merged_at": pull.merged.as_ref().map(|_| now()),
        "merge_commit_sha": pull.merged,
        "head": { "sha": head, "ref": pull.branch },
        "base": { "ref": "main" },
        "mergeable": mergeable,
        "mergeable_state": mergeable_state,
        "labels": labels,
        "user": { "login": "yard-agents[bot]" },
    })
}

enum Standing {
    Clean,
    /// Main has commits the head lacks, and they merge cleanly.
    Behind,
    Conflict,
}

fn standing(state: &State, head: &str) -> Standing {
    let Some(main) = state.resolve("main") else {
        return Standing::Clean;
    };
    let remote = state.remote();
    if git(remote, &["merge-base", "--is-ancestor", &main, head]).is_some() {
        return Standing::Clean;
    }
    match git(remote, &["merge-tree", "--write-tree", &main, head]) {
        Some(_) => Standing::Behind,
        None => Standing::Conflict,
    }
}

/// Squash `pull` onto main: one commit whose tree is main merged with the
/// head, refused 409 when `sha` is not the head and 405 when it conflicts.
fn merge(state: &mut State, at: usize, body: &Value) -> Answer {
    let pull = state.pulls[at].clone();
    if pull.state != "open" {
        return (405, json!({ "message": "Pull Request is not mergeable" }));
    }
    let Some(head) = state.resolve(&pull.branch) else {
        return (405, json!({ "message": "Pull Request is not mergeable" }));
    };
    if body["sha"].as_str().is_some_and(|sha| sha != head) {
        return (
            409,
            json!({ "message": "Head branch was modified. Review and try the merge again." }),
        );
    }
    let remote = state.remote().to_path_buf();
    let main = state.resolve("main").unwrap_or_default();
    let Some(tree) = git(&remote, &["merge-tree", "--write-tree", &main, &head]) else {
        return (405, json!({ "message": "Pull Request is not mergeable" }));
    };
    let tree = tree.lines().next().unwrap_or_default().to_string();
    let title = body["commit_title"].as_str().unwrap_or(&pull.title);
    let message = format!(
        "{title} (#{})\n\n{}",
        pull.number,
        body["commit_message"].as_str().unwrap_or_default()
    );
    let Some(commit) = git(
        &remote,
        &["commit-tree", &tree, "-p", &main, "-m", &message],
    ) else {
        return (500, json!({ "message": "commit-tree failed" }));
    };
    let commit = commit.trim().to_string();
    if git(&remote, &["update-ref", "refs/heads/main", &commit, &main]).is_none() {
        return (409, json!({ "message": "Base branch was modified" }));
    }
    let pull = &mut state.pulls[at];
    pull.state = "closed".to_string();
    pull.merged = Some(commit.clone());
    pull.head_at_end = Some(head);
    (
        200,
        json!({ "sha": commit, "merged": true, "message": "Pull Request successfully merged" }),
    )
}
