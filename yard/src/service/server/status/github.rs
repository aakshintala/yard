//! GitHub request usage in the shared CLI and HTTP status payload.
use crate::store::{Store, StoreError};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Add the GitHub fields outside the large status JSON construction.
pub(super) fn insert_github_status(status: &mut Value, mut github: Value) {
    status["github"] = github["apps"].take();
    status["github_callers"] = github["callers"].take();
    status["github_tickets"] = github["tickets"].take();
    status["github_unrecorded"] = github["unrecorded"].take();
}

pub(super) fn github_status(store: &Store) -> Result<(Value, String), StoreError> {
    let allowances = store.github_allowances()?;
    let counts = store.github_route_counts()?;
    let callers = store.github_usage_counts(false)?;
    let tickets = store.github_usage_counts(true)?;
    let mut apps = Vec::new();
    let mut text = String::new();
    for app in ["agents", "reviewer"] {
        let mut accounts: BTreeSet<Option<&str>> = allowances
            .iter()
            .filter(|a| a.app == app)
            .map(|a| Some(a.account.as_str()))
            .collect();
        accounts.extend(
            counts
                .iter()
                .filter(|r| r.app == app && r.account.is_some())
                .map(|r| r.account.as_deref()),
        );
        // An App with no account yet keeps one entry, for its unattributed calls.
        if accounts.is_empty() {
            accounts.insert(None);
        }
        for account in accounts {
            let allowance = allowances
                .iter()
                .find(|a| a.app == app && Some(a.account.as_str()) == account);
            let routes: Vec<_> = counts
                .iter()
                .filter(|r| r.app == app && r.account.as_deref() == account)
                .collect();
            let current = allowance
                .map(|a| json!({"remaining": a.remaining, "limit": a.limit, "reset": a.reset}));
            apps.push(
                json!({"app": app, "account": account, "allowance": current, "routes": routes}),
            );
            let name = match account {
                Some(account) => format!("{app} for {account}"),
                None => app.to_string(),
            };
            match allowance {
                Some(a) => {
                    text += &format!(
                        "\ngithub {name}: {} of {} remaining; resets {} (Unix seconds)",
                        a.remaining, a.limit, a.reset
                    )
                }
                None => text += &format!("\ngithub {name}: no current allowance"),
            }
            for route in routes {
                text += &format!(
                    "\n  {}: {} requests in the last hour",
                    route.name(),
                    route.count
                );
            }
        }
    }
    for (label, groups) in [("caller", &callers), ("ticket", &tickets)] {
        for group in groups {
            let name = group.name.as_deref().unwrap_or("unnamed");
            text += &format!(
                "\n  {label} {name}: {} non-304 responses, {} unchanged (304), {} unanswered in the last hour",
                group.charged, group.unchanged, group.unanswered
            );
        }
    }
    let gaps = store.github_gaps()?;
    for gap in &gaps {
        text += &format!(
            "\n  {} for {}: {} unrecorded in the window that resets {}",
            gap.app, gap.account, gap.unrecorded, gap.reset
        );
    }
    Ok((
        json!({"unrecorded": gaps, "apps": apps, "callers": callers, "tickets": tickets}),
        text,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{GithubCall, testing::store};
    use std::time::Duration;

    #[test]
    fn status_text_and_json_show_current_allowance_until_reset() {
        let (store, clock) = store();
        store
            .record_github_call_for_account(
                &GithubCall {
                    app: "agents".into(),
                    method: "GET".into(),
                    route: "/a".into(),
                    status: Some(200),
                    remaining: Some(900),
                    rate_limit: Some(5000),
                    rate_reset: Some(3600),
                    rate_resource: Some("core".into()),
                    installation_token: Some(true),
                    ticket: None,
                    actor: None,
                    outcome: None,
                    caller: None,
                },
                Some("first"),
            )
            .unwrap();
        for (caller, ticket, status, route) in [
            (Some("conductor"), Some(7), Some(200), "/a"),
            (Some("conductor"), Some(7), Some(304), "/b"),
            (Some("dispatcher"), Some(8), None, "/c"),
        ] {
            store
                .record_github_call(&GithubCall {
                    app: "reviewer".into(),
                    method: "GET".into(),
                    route: route.into(),
                    status,
                    remaining: None,
                    rate_limit: None,
                    rate_reset: None,
                    rate_resource: None,
                    installation_token: Some(true),
                    ticket: ticket.map(crate::types::TicketId),
                    actor: None,
                    outcome: None,
                    caller: caller.map(str::to_string),
                })
                .unwrap();
        }
        let (value, text) = github_status(&store).unwrap();
        assert!(
            value["callers"]
                .as_array()
                .unwrap()
                .contains(&json!({"name":"conductor","charged":1,"unchanged":1,"unanswered":0}))
        );
        assert!(
            value["tickets"]
                .as_array()
                .unwrap()
                .contains(&json!({"name":"7","charged":1,"unchanged":1,"unanswered":0}))
        );
        assert!(
            value["tickets"]
                .as_array()
                .unwrap()
                .contains(&json!({"name":"8","charged":0,"unchanged":0,"unanswered":1}))
        );
        assert!(
            text.contains("caller conductor: 1 non-304 responses, 1 unchanged (304), 0 unanswered")
        );
        assert_eq!(
            value["apps"][0]["allowance"],
            json!({"remaining":900,"limit":5000,"reset":3600})
        );
        assert_eq!(value["apps"][0]["routes"][0]["count"], 1);
        assert!(text.contains("900 of 5000 remaining; resets 3600"));
        // The reviewer's calls name no account: its one entry still counts them.
        assert!(value["apps"][1]["account"].is_null());
        assert_eq!(value["apps"][1]["routes"].as_array().unwrap().len(), 3);
        assert!(text.contains("github reviewer: no current allowance"));
        clock.advance(Duration::from_secs(3600));
        let (value, text) = github_status(&store).unwrap();
        assert!(value["apps"][0]["allowance"].is_null());
        assert!(text.contains("github agents for first: no current allowance"));
        assert!(!text.contains("900 of 5000"));
    }

    #[test]
    fn status_lists_each_account_of_an_app_with_its_own_figures() {
        let (store, _) = store();
        let record = |account: Option<&str>, route: &str, remaining| {
            let call = GithubCall {
                app: "agents".into(),
                method: "GET".into(),
                route: route.into(),
                status: Some(200),
                remaining: Some(remaining),
                rate_limit: Some(5000),
                rate_reset: Some(3600),
                rate_resource: Some("core".into()),
                installation_token: Some(true),
                ticket: None,
                actor: None,
                outcome: None,
                caller: None,
            };
            store
                .record_github_call_for_account(&call, account)
                .unwrap();
        };
        let routes = |text: &str| text.split("\n  caller").next().unwrap().to_string();
        record(Some("first"), "/a", 10);
        assert_eq!(
            routes(&github_status(&store).unwrap().1),
            "\ngithub agents for first: 10 of 5000 remaining; resets 3600 (Unix seconds)\
             \n  GET /a: 1 requests in the last hour\
             \ngithub reviewer: no current allowance"
        );
        record(Some("second"), "/b", 4990);
        // A row from before accounts were kept changes no account's figures.
        record(None, "/old", 1);
        let (value, text) = github_status(&store).unwrap();
        let found: Vec<_> = value["apps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                json!([
                    e["app"],
                    e["account"],
                    e["allowance"]["remaining"],
                    e["routes"][0]["route"]
                ])
            })
            .collect();
        assert_eq!(
            json!(found),
            json!([
                ["agents", "first", 10, "/a"],
                ["agents", "second", 4990, "/b"],
                ["reviewer", null, null, null]
            ])
        );
        assert!(text.contains("github agents for second: 4990 of 5000 remaining"));
        assert_eq!(
            value["unrecorded"],
            json!([
                {"app": "agents", "account": "first", "reset": 3600, "unrecorded": 0},
                {"app": "agents", "account": "second", "reset": 3600, "unrecorded": 0}
            ])
        );
    }
}
