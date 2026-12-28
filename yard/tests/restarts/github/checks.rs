//! The fake GitHub's commits and their checks (t-988): refs and commits on
//! the bare remote, one passing `ci` check run and one passing Actions run
//! on every commit there, and the statuses yardd posts. A run's logs, jobs
//! and reruns are not served: no case fails CI.
//! Edit it for: what the server answers about commits, checks and Actions.

use serde_json::{Value, json};

use super::{Answer, Request, State, git, not_found, now};

/// The workflow and check every commit passes, as `required_checks` and
/// `main_checks` name it.
const CI: &str = "ci";

/// The file of the workflow every run is of.
const WORKFLOW: &str = ".github/workflows/yard.yml";

pub fn route(state: &mut State, request: &Request, rest: &[&str]) -> Answer {
    match (request.method.as_str(), rest) {
        ("GET", ["git", "ref", "heads", branch @ ..]) => match state.resolve(&branch.join("/")) {
            Some(sha) => (
                200,
                json!({ "ref": format!("refs/heads/{}", branch.join("/")), "object": { "sha": sha, "type": "commit" } }),
            ),
            None => not_found(&request.path),
        },
        ("GET", ["commits"]) => commits(state, request),
        ("GET", ["commits", reference, "check-runs"]) => match state.resolve(reference) {
            Some(sha) => (200, check_runs(state, &sha, request)),
            None => not_found(&request.path),
        },
        ("GET", ["commits", reference, "status"]) => match state.resolve(reference) {
            Some(sha) => (200, combined(state, &sha, request)),
            None => not_found(&request.path),
        },
        ("GET", ["commits", sha, "pulls"]) => (200, super::pulls::of_commit(state, sha)),
        ("POST", ["statuses", sha]) => {
            let context = request.body["context"].as_str().unwrap_or("default");
            let posted = request.body["state"].as_str().unwrap_or("pending");
            state
                .statuses
                .entry(sha.to_string())
                .or_default()
                .insert(context.to_string(), posted.to_string());
            (
                201,
                json!({ "context": context, "state": posted, "id": state.id() }),
            )
        }
        ("GET", ["actions", "runs"]) | ("GET", ["actions", "workflows", _, "runs"]) => {
            (200, runs(state, request))
        }
        ("GET", ["actions", "workflows", _]) => (200, json!({ "name": "yard", "path": WORKFLOW })),
        ("GET", ["actions", "runs", run, "artifacts"]) => (200, artifacts(state, run)),
        _ => not_found(&request.path),
    }
}

/// `?sha=<branch>&per_page=<n>`: the newest commits first.
fn commits(state: &State, request: &Request) -> Answer {
    let branch = request.query.get("sha").map_or("main", String::as_str);
    let count = request
        .query
        .get("per_page")
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(30);
    let Some(head) = state.resolve(branch) else {
        return not_found(branch);
    };
    let listed = git(
        state.remote(),
        &[
            "rev-list",
            "--first-parent",
            &format!("--max-count={count}"),
            &head,
        ],
    )
    .unwrap_or_default();
    let listed: Vec<Value> = listed
        .lines()
        .map(|sha| json!({ "sha": sha, "commit": { "message": "" } }))
        .collect();
    (200, Value::Array(listed))
}

/// The one `ci` run, on its first page: passed, unless it is still going.
fn check_runs(state: &State, sha: &str, request: &Request) -> Value {
    let first = request.query.get("page").is_none_or(|page| page == "1");
    let runs: Vec<Value> = first
        .then(|| {
            json!({
                "id": run_id(state, sha),
                "name": CI,
                "head_sha": sha,
                "status": if state.ci_running { "in_progress" } else { "completed" },
                "conclusion": (!state.ci_running).then_some("success"),
                "app": { "slug": "github-actions" },
            })
        })
        .into_iter()
        .collect();
    json!({ "total_count": runs.len(), "check_runs": runs })
}

/// The statuses posted on `sha`, each context's latest, on the first page.
fn combined(state: &State, sha: &str, request: &Request) -> Value {
    let first = request.query.get("page").is_none_or(|page| page == "1");
    let statuses: Vec<Value> = state
        .statuses
        .get(sha)
        .into_iter()
        .flatten()
        .filter(|_| first)
        .map(|(context, posted)| json!({ "context": context, "state": posted }))
        .collect();
    let overall = match statuses.iter().all(|s| s["state"] == "success") {
        true => "success",
        false => "pending",
    };
    json!({ "sha": sha, "state": overall, "statuses": statuses, "total_count": statuses.len() })
}

/// `?head_sha=<sha>` or `?branch=<b>`: the one passing run on that commit.
fn runs(state: &State, request: &Request) -> Value {
    let first = request.query.get("page").is_none_or(|page| page == "1");
    let sha = match request.query.get("head_sha") {
        Some(sha) => state.resolve(sha),
        None => request
            .query
            .get("branch")
            .and_then(|branch| state.resolve(branch)),
    };
    let runs: Vec<Value> = sha
        .filter(|_| first)
        .map(|sha| {
            json!({
                "id": run_id(state, &sha),
                "workflow_id": 1,
                "name": "yard",
                "head_sha": sha,
                "head_branch": "main",
                "path": WORKFLOW,
                "workflow_id": 1,
                "repository": { "id": 1 },
                "event": "push",
                "status": "completed",
                "conclusion": "success",
                "run_attempt": 1,
                "updated_at": now(),
            })
        })
        .into_iter()
        .collect();
    json!({ "total_count": runs.len(), "workflow_runs": runs })
}

/// The Linux release artifact of `run`, when a case gave its commit one.
fn artifacts(state: &State, run: &str) -> Value {
    let listed: Vec<Value> = state
        .release
        .iter()
        .filter(|(commit, ..)| run_id(state, commit).to_string() == run)
        .map(|(commit, _, digest)| {
            json!({
                "id": 1,
                "name": "yard-release-linux",
                "expired": false,
                "digest": digest,
                "workflow_run": {
                    "id": run_id(state, commit),
                    "head_sha": commit,
                    "head_branch": "main",
                    "repository_id": 1,
                    "head_repository_id": 1,
                },
            })
        })
        .collect();
    json!({ "total_count": listed.len(), "artifacts": listed })
}

/// A run id that is the same for a commit at every read: its sha's first
/// seven hex digits.
fn run_id(_state: &State, sha: &str) -> i64 {
    i64::from_str_radix(&sha[..7.min(sha.len())], 16).unwrap_or(1)
}
