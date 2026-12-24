//! Who an unset route goes to: the chief, or the role `[tickets]
//! unknown_filer` names (D-1708-1).

use super::*;

/// A config whose roles are chief, fiber and yard, with every route unset.
/// `chief` is the chief of staff's table.
fn three_roles(chief: &str) -> Config {
    let roles = format!(
        "\n[roles]\nstandup_chair = \"chief\"\n\n[roles.chief]\n{chief}\n[roles.fiber]\n\n[roles.yard]\n"
    );
    let text = testing::only("yard.db", "yard") + &roles;
    Config::parse(&text, Path::new("")).unwrap()
}

/// The role each `[alerts]` key with no repo of its own goes to.
fn alert_roles(alerts: &Alerts) -> [&RoleList; 9] {
    [
        &alerts.host,
        &alerts.github_repo,
        &alerts.ci_queued,
        &alerts.token_cap,
        &alerts.activation_failed,
        &alerts.quota,
        &alerts.ci,
        &alerts.github,
        &alerts.idle,
    ]
}

const CHIEF: &str = "activations = false\nchief = true\n";

#[test]
fn unset_alerts_go_to_the_chief_and_triage_to_the_unknown_filer() {
    let config = three_roles(CHIEF);
    assert_eq!(config.role_names(), ["chief", "fiber", "yard"]);
    for role in alert_roles(&config.alerts) {
        assert_eq!(role.names(), ["chief"]);
    }
    let routing = config.park_routing();
    for role in alert_roles(&routing.alerts) {
        assert_eq!(role.names(), ["chief"]);
    }
    assert_eq!(routing.triage, "yard");
}

#[test]
fn with_no_chief_unset_alerts_go_to_the_unknown_filer() {
    let config = three_roles("");
    for role in alert_roles(&config.alerts) {
        assert_eq!(role.names(), ["yard"]);
    }
    assert_eq!(config.park_routing().triage, "yard");
}

/// An import's park file with no `for:` line goes to the repo's role
/// (move.md section 3), chief or none.
#[test]
fn an_unset_import_scheduler_is_the_repos_role() {
    for chief in [CHIEF, ""] {
        let config = three_roles(chief);
        assert_eq!(config.repo_scheduler("example/widgets"), "yard");
    }
}

/// The chief ratifies for a role that names no ratifier, and has none.
#[test]
fn an_unset_ratifier_is_the_chief() {
    let ratifiers = three_roles(CHIEF).ratifiers();
    assert_eq!(ratifiers.len(), 2, "{ratifiers:?}");
    assert_eq!(ratifiers["fiber"], "chief");
    assert_eq!(ratifiers["yard"], "chief");
    assert!(three_roles("").ratifiers().is_empty());
}

#[test]
fn no_role_holds_workflows_by_its_name() {
    let text = testing::only("yard.db", "switchyard") + "\n[roles.switchyard]\n";
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert!(config.park_routing().workflows.is_empty());
}

#[test]
fn a_config_with_no_role_table_fails_the_load() {
    let error = Config::parse(&testing::text("yard.db"), Path::new("")).unwrap_err();
    assert!(error.to_string().contains("flywheel"), "{error}");
}
