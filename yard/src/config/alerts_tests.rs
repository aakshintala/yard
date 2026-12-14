//! `[alerts]`: the roles alerts go to, and the minutes for the owner and
//! for a role's presence (console-api.md, Alerts a role acts on).

use std::path::Path;

use super::{Config, testing};

#[test]
fn alerts_name_configured_roles_and_wait_at_least_a_minute_for_the_owner() {
    let text = testing::text("yard.db");
    let alerts = Config::parse(&text, Path::new(""))
        .unwrap()
        .park_routing()
        .alerts;
    assert_eq!(alerts.host, "switchyard");
    assert_eq!(alerts.github_repo, "switchyard");
    assert_eq!(alerts.ci_queued, "switchyard");
    assert_eq!(alerts.token_cap, "flywheel");
    assert_eq!(alerts.activation_failed, "switchyard");
    assert_eq!(alerts.owner_after_minutes, 60);
    assert_eq!(alerts.present_minutes, 20);
    let set = format!(
        "{text}\n[roles.machines]\n\n[alerts]\nhost = \"machines\"\ntoken_cap = \"surveyor\"\n\
         owner_after_minutes = 5\n"
    );
    let alerts = Config::parse(&set, Path::new("")).unwrap().alerts;
    assert_eq!(
        (
            alerts.host.as_str(),
            alerts.token_cap.as_str(),
            alerts.owner_after_minutes
        ),
        ("machines", "surveyor", 5)
    );
    for key in [
        "host",
        "github_repo",
        "ci_queued",
        "token_cap",
        "activation_failed",
    ] {
        let bad = format!("{text}\n[alerts]\n{key} = \"nobody\"\n");
        let error = Config::parse(&bad, Path::new("")).unwrap_err().to_string();
        assert!(
            error.contains(&format!(
                "[alerts] {key} = \"nobody\" names no configured role"
            )),
            "{error}"
        );
    }
    for key in ["owner_after_minutes", "present_minutes"] {
        let zero = format!("{text}\n[alerts]\n{key} = 0\n");
        let error = Config::parse(&zero, Path::new("")).unwrap_err().to_string();
        assert!(error.contains(&format!("{key} is 0")), "{error}");
    }
}
