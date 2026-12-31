use std::path::Path;

use harness::{Compaction, RoleCapabilities};

use super::super::{Config, testing};
use super::*;

const SOL: &str = "{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }";
const GROK: &str = "{ model = \"grok-x\", effort = \"medium\", family = \"family-b\" }";

const AGY: &str = "{ model = \"gemini-x\", effort = \"medium\", family = \"family-b\" }";
const HARNESSES: &str = "[harness.grok]\nprogram = \"grok\"\nmodels = [\"grok-\"]\n\
    [harness.antigravity]\nprogram = \"agy\"\nmodels = [\"gemini-\"]\n";

/// A config whose coordinator has `model` and, on the tools `claude`, `grok`
/// and `antigravity`, no activations: a test turns them on in what it parsed.
fn config(model: &str) -> Config {
    let dir = crate::testing::TempDir::new("role-tools", "config");
    std::fs::write(
        dir.path().join("charter.md"),
        format!("# Coordinator\n{}", testing::MAY_DECIDE),
    )
    .unwrap();
    let text = format!(
        "{}\n{HARNESSES}\
         [roles.coordinator]\ncharter = \"charter.md\"\nmodel = {model}\nactivations = false\n",
        testing::full("yard.db")
    );
    let mut config = testing::parse(&text, dir.path()).unwrap();
    config
        .roles
        .as_mut()
        .and_then(|roles| roles.get_mut("coordinator"))
        .unwrap()
        .activations = true;
    config
}

/// Load a config whose activating coordinator has the keys `table`, with the
/// authority and rules files set.
fn load(dir: &Path, table: &str) -> Result<Config, String> {
    let charter = format!("# Coordinator\n{}", testing::MAY_DECIDE);
    std::fs::write(dir.join("charter.md"), charter).unwrap();
    testing::authority_file(dir);
    testing::rules_file(dir);
    let text = format!(
        "{}\n{HARNESSES}\
         [roles]\nauthority = \"authority.md\"\nauto_mode_rules = \"auto-mode.json\"\n\
         [roles.coordinator]\ncharter = \"charter.md\"\nactivations = true\n{table}",
        testing::full("yard.db")
    );
    testing::parse(&text, dir).map_err(|error| error.to_string())
}

/// A tool that can run a role, with or without a reviewer.
fn tool(reviewer: bool) -> RoleCapabilities {
    RoleCapabilities {
        reviewer,
        compaction: Compaction::Unseen,
        resume_by_id: true,
        clean_start: true,
        environment: true,
        system_text: true,
        rules: false,
        hooks: false,
        refused: None,
    }
}

/// `grok` as a tool with no reviewer that could otherwise run a role.
fn unreviewed(name: &str) -> Option<RoleCapabilities> {
    match name {
        "claude" => Some(tool(true)),
        "grok" => Some(tool(false)),
        _ => None,
    }
}

#[test]
fn a_tool_that_cannot_run_a_role_is_refused_for_a_fallback_model_too() {
    for model in [AGY.to_string(), format!("[{SOL}, {AGY}]")] {
        assert_eq!(
            check(&config(&model), &declared).unwrap_err(),
            "[roles.coordinator]: model \"gemini-x\" runs on antigravity, which can't run a role yet: \
             its reviewer let through an upload it should have refused, and no other protection \
             has been agreed. Pick a model served by another tool."
        );
    }
    check(&config(SOL), &declared).unwrap();
}

#[test]
fn with_no_reviewer_only_what_is_missing_is_listed() {
    let said = |account: bool, enforce: Enforce| {
        let mut config = config(GROK);
        config.identity.enforce = enforce;
        let role = config
            .roles
            .as_mut()
            .and_then(|roles| roles.get_mut("coordinator"))
            .unwrap();
        role.account = account.then(|| "yard-role-coordinator".to_string());
        check(&config, &unreviewed)
    };
    let refusal = |missing: &str| {
        Err(format!(
            "[roles.coordinator]: model \"grok-x\" runs on grok, which has no permission \
             reviewer yard can use. Such a role needs its own account and [identity] enforce \
             = \"on\". Missing: {missing}. Set these, or pick a model served by a tool with a \
             reviewer (claude)."
        ))
    };
    const ACCOUNT: &str = "its own account (set account in [roles.coordinator])";
    assert_eq!(said(false, Enforce::On), refusal(ACCOUNT));
    assert_eq!(said(true, Enforce::Warn), refusal("enforce is \"warn\""));
    assert_eq!(
        said(false, Enforce::Warn),
        refusal(&format!("{ACCOUNT}; enforce is \"warn\""))
    );
    assert_eq!(said(true, Enforce::On), Ok(()));
}

#[test]
fn fiber_is_accepted_only_with_the_roles_own_account_and_enforce_on() {
    let fiber = "{ model = \"fiber/p/m\", effort = \"medium\", family = \"family-b\" }";
    let said = |account: Option<&str>, enforce: Enforce| {
        let mut config = config(fiber);
        config.identity.enforce = enforce;
        let roles = config.roles.as_mut().unwrap();
        roles.get_mut("coordinator").unwrap().account = account.map(str::to_string);
        check(&config, &declared)
    };
    assert_eq!(said(Some("yard-role-coordinator"), Enforce::On), Ok(()));
    for (account, enforce, missing) in [
        (None, Enforce::On, "Missing: its own account"),
        (Some("yard"), Enforce::On, "Missing: its own account"),
        (
            Some("yard-role-coordinator"),
            Enforce::Warn,
            "Missing: enforce is \"warn\"",
        ),
        (
            Some("yard-role-coordinator"),
            Enforce::Off,
            "Missing: enforce is \"off\"",
        ),
    ] {
        let error = said(account, enforce).unwrap_err();
        assert!(
            error.contains("runs on fiber") && error.contains(missing),
            "{error}"
        );
    }
}

#[test]
fn an_account_shared_with_yardd_or_another_role_is_not_the_roles_own() {
    let said = |mine: &str, other: &str| {
        let mut config = config(GROK);
        config.identity.enforce = Enforce::On;
        let roles = config.roles.as_mut().unwrap();
        let mut second = roles["coordinator"].clone();
        second.account = Some(other.to_string());
        roles.get_mut("coordinator").unwrap().account = Some(mine.to_string());
        roles.insert("surveyor".to_string(), second);
        check(&config, &unreviewed)
    };
    for (mine, other) in [("yard", "yard-role-b"), ("yard-role-a", "yard-role-a")] {
        let error = said(mine, other).unwrap_err();
        assert!(
            error.contains("[roles.coordinator]")
                && error.contains("Missing: its own account (set account in"),
            "{mine}, {other}: {error}"
        );
    }
    assert_eq!(said("yard-role-a", "yard-role-b"), Ok(()));
}

#[test]
fn config_load_refuses_a_role_whose_fallback_is_on_a_tool_that_cannot_hold_it() {
    let dir = crate::testing::TempDir::new("role-tools", "load");
    let error = load(dir.path(), &format!("model = [{SOL}, {AGY}]\n")).unwrap_err();
    assert!(
        error.contains(
            "[roles.coordinator]: model \"gemini-x\" runs on antigravity, which can't run a role yet"
        ),
        "{error}"
    );
    // Grok Build's own reviewer counts: no account, enforce off.
    load(dir.path(), &format!("model = [{SOL}, {GROK}]\n")).unwrap();
}

#[test]
fn an_owner_thread_model_is_reached_like_any_other() {
    let dir = crate::testing::TempDir::new("role-tools", "owner-threads");
    let thread = "{ model = \"claude-thread\", effort = \"medium\", family = \"family-b\" }";
    let table = format!(
        "model = {SOL}\n[roles.coordinator.owner_threads]\nstart = \"sonnet\"\nsonnet = {thread}\n"
    );
    let mut config = load(dir.path(), &table).unwrap();
    // The owner-thread model is now served by antigravity alone.
    let claude = config.harness.get_mut("claude").unwrap();
    claude.models.retain(|model| model != "claude-");
    let agy = config.harness.get_mut("antigravity").unwrap();
    agy.models.push("claude-".to_string());
    let error = check(&config, &declared).unwrap_err();
    assert!(
        error.contains("model \"claude-thread\" runs on antigravity"),
        "{error}"
    );
}

#[test]
fn with_no_reviewed_tool_configured_none_is_offered() {
    let mut config = config(GROK);
    config.harness.retain(|name, _| name == "grok");
    let error = check(&config, &unreviewed).unwrap_err();
    assert!(error.ends_with("enforce is \"off\". Set these."), "{error}");
}

#[test]
fn an_install_with_no_claude_loads() {
    let claude = "[harness.claude]\nprogram = \"claude\"\n";
    let text = testing::full("yard.db");
    assert!(text.contains(claude));
    let text = text.replace(claude, "[harness.grok]\nprogram = \"grok\"\n");
    let config = testing::parse(&text, Path::new("/nowhere")).unwrap();
    assert!(!config.harness.contains_key("claude"));
}
