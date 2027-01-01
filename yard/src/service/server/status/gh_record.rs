//! The call log's rows for the requests `yard gh` reports.

use super::super::super::actor::{Caller, Presented};
use crate::cli::{CliError, GhRequest, Output};
use crate::store::{GithubCall, Store};

/// Path words that name a kind of thing. Any other segment may be a name, a
/// number or a secret, and is not kept.
const WORDS: &[&str] = &[
    "actions",
    "app",
    "artifacts",
    "blobs",
    "branches",
    "cancel",
    "check-runs",
    "check-suites",
    "comments",
    "commits",
    "compare",
    "contents",
    "dispatches",
    "files",
    "git",
    "graphql",
    "heads",
    "installation",
    "issues",
    "jobs",
    "labels",
    "latest",
    "logs",
    "merge",
    "orgs",
    "pulls",
    "rate_limit",
    "ref",
    "refs",
    "releases",
    "rerun",
    "rerun-failed-jobs",
    "reviews",
    "runs",
    "search",
    "status",
    "statuses",
    "tags",
    "trees",
    "user",
    "users",
    "workflows",
    "zip",
];

fn route(path: &str) -> String {
    let path = path.split(['?', '#']).next().unwrap_or("");
    let mut segments = path.split('/').filter(|s| !s.is_empty());
    let mut route = String::new();
    while let Some(segment) = segments.next() {
        if segment == "repos" && route.is_empty() {
            route.push_str("/repos/{owner}/{repo}");
            segments.next();
            segments.next();
        } else if WORDS.contains(&segment) {
            route = route + "/" + segment;
        } else {
            route.push_str("/{x}");
        }
    }
    route
}

/// One row per request in `text`, under the caller and, for a role's
/// activation, its session.
pub(crate) fn gh_record(
    store: &Store,
    caller: &Caller,
    repo: &str,
    text: &str,
) -> Result<Output, CliError> {
    let account = repo
        .split_once('/')
        .map(|(owner, _)| owner)
        .filter(|owner| !owner.is_empty());
    let requests: Vec<GhRequest> = serde_json::from_str(text)?;
    let actor = caller.actor.name();
    let session = match &caller.token {
        Presented::Valid(token) => token.activation_id,
        _ => None,
    };
    let part = match session {
        Some(id) => format!("gh {actor} A-{id}"),
        None => format!("gh {actor}"),
    };
    for request in requests {
        let route = route(&request.path);
        let resource = match route.as_str() {
            "/graphql" => Some("graphql"),
            // Reading the allowance is not charged against it.
            "/rate_limit" => None,
            r if r.starts_with("/search/") => Some("search"),
            _ => Some("core"),
        };
        // `gh`'s trace gives no method, status or rate figures.
        store.record_github_call_for_account(
            &GithubCall {
                app: "agents".to_string(),
                method: "gh".to_string(),
                route,
                status: None,
                remaining: None,
                rate_limit: None,
                rate_reset: None,
                rate_resource: resource.map(String::from),
                installation_token: Some(true),
                ticket: None,
                actor: Some(actor.clone()),
                outcome: None,
                caller: Some(part.clone()),
            },
            account,
        )?;
    }
    Ok(Output {
        value: serde_json::Value::Null,
        text: String::new(),
        code: 0,
        raw: false,
        notes: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::actor::Actor;
    use crate::store::Token;
    use crate::store::testing::store;
    use crate::types::Timestamp;

    #[test]
    fn a_reported_request_keeps_its_session_and_route_and_no_secret() {
        let (store, _) = store();
        // Two activations of one role stay apart.
        let session = |activation_id| Caller {
            actor: Actor::Identity("role:chief".into()),
            token: Presented::Valid(Box::new(Token {
                id: 1,
                identity: "role:chief".into(),
                scope: serde_json::json!({}),
                bind_uid: None,
                ticket: None,
                claim_gen: None,
                created_at: Timestamp(0),
                expires_at: None,
                revoked_at: None,
                revoked_by: None,
                last_used_at: None,
                last_used_from: None,
                replaces: None,
                activation_id: Some(activation_id),
            })),
        };
        // Yard's own rows: a fall of two, one of them the second row's.
        let own = |remaining| GithubCall {
            app: "agents".into(),
            method: "GET".into(),
            route: "/a".into(),
            status: Some(200),
            remaining: Some(remaining),
            rate_limit: Some(10),
            rate_reset: Some(99),
            rate_resource: Some("core".into()),
            installation_token: Some(true),
            ticket: None,
            actor: None,
            outcome: None,
            caller: None,
        };
        let gap = || store.github_gaps().unwrap()[0].unrecorded;
        store
            .record_github_call_for_account(&own(9), Some("o"))
            .unwrap();
        store
            .record_github_call_for_account(&own(7), Some("o"))
            .unwrap();
        // Neither of these is charged to the core allowance.
        let free = r#"[{"path":"/rate_limit"},{"path":"/graphql"}]"#;
        gh_record(&store, &session(7), "o/r", free).unwrap();
        assert_eq!(gap(), 1);
        let text = r#"[{"path":"/repos/o/r/contents/ghs_SECRET?t=SECRET"}]"#;
        gh_record(&store, &session(8), "o/r", text).unwrap();
        let routes = store.github_route_counts().unwrap();
        assert!(
            routes
                .iter()
                .filter(|r| r.method == "gh")
                .all(|r| r.account.as_deref() == Some("o"))
        );
        assert_eq!(gap(), 0);
        let rows = store.github_calls(Timestamp(0)).unwrap();
        let row = &rows[4].1;
        assert_eq!(row.route, "/repos/{owner}/{repo}/contents/{x}");
        assert_eq!(row.caller.as_deref(), Some("gh chief A-8"));
        assert_eq!(rows[2].1.caller.as_deref(), Some("gh chief A-7"));
        assert_eq!((row.method.as_str(), row.status), ("gh", None));
        assert!(!format!("{rows:?}").contains("SECRET"));
        // No `gh` row is called unanswered, and `/rate_limit` is not charged.
        let usage = store.github_usage_counts(false).unwrap();
        let found: Vec<_> = usage
            .iter()
            .map(|u| (u.name.as_deref(), u.charged, u.unanswered))
            .collect();
        assert_eq!(
            found,
            [
                (None, 2, 0),
                (Some("gh chief A-7"), 1, 0),
                (Some("gh chief A-8"), 1, 0)
            ]
        );
    }
}
