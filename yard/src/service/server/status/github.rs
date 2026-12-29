//! GitHub request usage in the shared CLI and HTTP status payload.
use crate::store::{Store, StoreError};
use serde_json::{Value, json};

pub(super) fn github_status(store: &Store) -> Result<(Value, String), StoreError> {
    let allowances = store.github_allowances()?;
    let counts = store.github_route_counts()?;
    let mut apps = Vec::new();
    let mut text = String::new();
    for app in ["agents", "reviewer"] {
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
    Ok((json!(apps), text))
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
        let (value, text) = github_status(&store).unwrap();
        assert_eq!(
            value[0]["allowance"],
            json!({"remaining":900,"limit":5000,"reset":3600})
        );
        assert_eq!(value[0]["routes"][0]["count"], 1);
        assert!(text.contains("900 of 5000 remaining; resets 3600"));
        assert!(text.contains("github reviewer: no current allowance"));
        clock.advance(Duration::from_secs(3600));
        let (value, text) = github_status(&store).unwrap();
        assert!(value[0]["allowance"].is_null());
        assert!(text.contains("github agents: no current allowance"));
        assert!(!text.contains("900 of 5000"));
    }
}
