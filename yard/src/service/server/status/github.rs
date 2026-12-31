//! GitHub request usage in the shared CLI and HTTP status payload.
use crate::store::{Store, StoreError};
use serde_json::{Value, json};

/// Add the GitHub fields outside the large status JSON construction.
pub(super) fn insert_github_status(status: &mut Value, mut github: Value) {
    status["github"] = github["apps"].take();
    status["github_callers"] = github["callers"].take();
    status["github_tickets"] = github["tickets"].take();
    status["github_unrecorded"] = github["unrecorded"].take();
}

/// `one_app`: the install has one App, and every call is named `agents`.
pub(super) fn github_status(store: &Store, one_app: bool) -> Result<(Value, String), StoreError> {
    let allowances = store.github_allowances()?;
    let counts = store.github_route_counts()?;
    let callers = store.github_usage_counts(false)?;
    let tickets = store.github_usage_counts(true)?;
    let mut apps = Vec::new();
    let mut text = String::new();
    let names: &[&str] = match one_app {
        true => &["agents"],
        false => &["agents", "reviewer"],
    };
    for &app in names {
        let allowance = allowances.iter().find(|a| a.app == app);
        let routes: Vec<_> = counts.iter().filter(|r| r.app == app).collect();
        let current = allowance
            .map(|a| json!({"remaining": a.remaining, "limit": a.limit, "reset": a.reset}));
        apps.push(json!({"app": app, "allowance": current, "routes": routes}));
        match allowance {
            Some(a) => {
                text += &format!(
                    "\ngithub {app}: {} of {} remaining; resets {} (Unix seconds)",
                    a.remaining, a.limit, a.reset
                )
            }
            None => text += &format!("\ngithub {app}: no current allowance"),
        }
        for route in routes {
            text += &format!(
                "\n  {}: {} requests in the last hour",
                route.name(),
                route.count
            );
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
            "\n  {}: {} unrecorded in the window that resets {}",
            gap.app, gap.unrecorded, gap.reset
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
            .record_github_call(&GithubCall {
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
            })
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
        let (value, text) = github_status(&store, false).unwrap();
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
        assert!(text.contains("github reviewer: no current allowance"));
        let (one, text) = github_status(&store, true).unwrap();
        assert_eq!(one["apps"], json!([value["apps"][0]]));
        assert!(!text.contains("github reviewer"), "{text}");
        clock.advance(Duration::from_secs(3600));
        let (value, text) = github_status(&store, false).unwrap();
        assert!(value["apps"][0]["allowance"].is_null());
        assert!(text.contains("github agents: no current allowance"));
        assert!(!text.contains("900 of 5000"));
    }
}
