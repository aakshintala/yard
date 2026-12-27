use std::path::Path;

use harness::{Compaction, RoleCapabilities};

use super::super::{Config, testing};
use super::*;

const SOL: &str = "{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }";
const GROK: &str = "{ model = \"grok-x\", effort = \"medium\", family = \"family-b\" }";

/// A config whose coordinator has `model` and, on the tools `claude` and
/// `grok`, no activations: a test turns them on in what it parsed.
fn config(model: &str) -> Config {
    let dir = crate::testing::TempDir::new("role-tools", "config");
    std::fs::write(
        dir.path().join("charter.md"),
        format!("# Coordinator\n{}", testing::MAY_DECIDE),
    )
    .unwrap();
    let text = format!(
        "{}\n[harness.grok]\nprogram = \"grok\"\nmodels = [\"grok-\"]\n\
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
    for model in [GROK.to_string(), format!("[{SOL}, {GROK}]")] {
        assert_eq!(
            check(&config(&model), &declared).unwrap_err(),
            "[roles.coordinator]: model \"grok-x\" runs on grok, which can't run a role yet: \
             yard can't start it without your own connectors. Pick a model served by another \
             tool."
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
