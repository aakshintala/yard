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
pub(crate) fn gh_record(store: &Store, caller: &Caller, text: &str) -> Result<Output, CliError> {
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
        let method = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"]
            .into_iter()
            .find(|method| *method == request.method)
            .unwrap_or("OTHER");
        store.record_github_call(&GithubCall {
            app: "agents".to_string(),
            method: method.to_string(),
            route: route(&request.path),
            status: request.status,
            remaining: request.remaining,
            rate_limit: request.limit,
            rate_reset: request.reset,
            rate_resource: request
                .resource
                .filter(|r| ["core", "graphql", "search"].contains(&r.as_str())),
            installation_token: Some(true),
            ticket: None,
            actor: Some(actor.clone()),
            outcome: None,
            caller: Some(part.clone()),
        })?;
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
        let text = r#"[{"method":"GET","path":"/repos/o/r/contents/ghs_SECRET?t=SECRET",
            "status":200,"remaining":9,"limit":10,"reset":99,"resource":"core"}]"#;
        gh_record(&store, &session(7), text).unwrap();
        gh_record(&store, &session(8), text).unwrap();
        let rows = store.github_calls(Timestamp(0)).unwrap();
        let mut callers: Vec<_> = rows.iter().map(|r| r.1.caller.as_deref()).collect();
        callers.sort();
        assert_eq!(callers, [Some("gh chief A-7"), Some("gh chief A-8")]);
        let row = &rows[0].1;
        assert_eq!(row.route, "/repos/{owner}/{repo}/contents/{x}");
        assert_eq!((row.remaining, row.rate_reset), (Some(9), Some(99)));
        assert!(!format!("{rows:?}").contains("SECRET"));
    }
}
