use super::*;
use crate::config::testing;
use std::path::Path;

fn safe_config() -> Config {
    let text = testing::full("yard.db")
        .replace(
            "key_path = \"keys/agents.pem\"",
            "key_credential = \"agents.pem\"",
        )
        .replace(
            "key_path = \"keys/reviewer.pem\"",
            "key_credential = \"reviewer.pem\"",
        )
        + "\n[harness.grok]\nprogram = \"grok\"\nmodels = [\"grok-\"]\n";
    let mut config = Config::parse(&text, Path::new(".")).unwrap();
    config
        .hosts
        .get_mut(&config.service.host)
        .unwrap()
        .worker_token = Some("token".into());
    config
}

#[test]
fn mac_home_names_each_unsafe_setting_and_other_contexts_are_unchanged() {
    let safe = safe_config();
    assert!(safe.check_mac_home("macos", true).is_ok());
    // An activating role on a supported tool with its own account is safe too.
    let text = testing::full("yard.db").replace(
        "[roles.surveyor]\n",
        "[roles.surveyor]\nmodel = { model = \"model-a\", family = \"family-a\" }\n",
    );
    let parsed = Config::parse(&text, Path::new(".")).unwrap();
    let mut active = safe.clone();
    let role = active.roles.as_mut().unwrap().get_mut("surveyor").unwrap();
    role.model = parsed.roles.unwrap().remove("surveyor").unwrap().model;
    role.activations = true;
    role.account = Some("yard-role-surveyor".into());
    assert_eq!(
        active.harness_for("model-a").map(|(name, _)| name),
        Some("claude")
    );
    assert!(active.check_mac_home("macos", true).is_ok());
    // Pi's file login is supported even though its role driver is not built yet.
    let mut pi = active.clone();
    let harness = pi.harness.remove("claude").unwrap();
    pi.harness.insert("pi".into(), harness);
    assert_eq!(pi.harness_for("model-a").map(|(name, _)| name), Some("pi"));
    assert!(pi.check_mac_home("macos", true).is_ok());

    // Sharing an account defeats the separation, even with enforcement off.
    let mut shared = active.clone();
    let role = shared.roles.as_mut().unwrap().get_mut("flywheel").unwrap();
    role.activations = true;
    role.account = Some("yard-role-surveyor".into());
    let message = shared.check_mac_home("macos", true).unwrap_err();
    assert!(message.contains("[roles.surveyor] account"), "{message}");
    assert!(message.contains("[roles.flywheel] account"), "{message}");
    let mut no_github = safe.clone();
    no_github.github = None;
    no_github.repos.clear();
    assert!(no_github.check_mac_home("macos", true).is_ok());

    let mut cases = Vec::new();
    let mut missing = safe.clone();
    missing
        .roles
        .as_mut()
        .unwrap()
        .get_mut("surveyor")
        .unwrap()
        .activations = true;
    cases.push((missing.clone(), "[roles.surveyor] account"));
    missing
        .roles
        .as_mut()
        .unwrap()
        .get_mut("surveyor")
        .unwrap()
        .account = Some("yard".into());
    cases.push((missing, "[roles.surveyor] account"));
    let mut host = safe.clone();
    host.hosts.get_mut(&host.service.host).unwrap().worker_token = None;
    cases.push((host, "worker_token"));
    for name in ["agents", "reviewer"] {
        let mut config = safe.clone();
        let github = config.github.as_mut().unwrap();
        let app = if name == "agents" {
            &mut github.agents
        } else {
            github.reviewer.as_mut().unwrap()
        };
        app.key_path = Some("key.pem".into());
        cases.push((
            config,
            if name == "agents" {
                "[github.agents] key_path"
            } else {
                "[github.reviewer] key_path"
            },
        ));
    }
    for (config, expected) in cases {
        assert!(
            config
                .check_mac_home("macos", true)
                .unwrap_err()
                .contains(expected)
        );
        assert!(config.check_mac_home("linux", true).is_ok());
        assert!(config.check_mac_home("macos", false).is_ok());
    }
    let mut combined = safe;
    combined
        .hosts
        .get_mut(&combined.service.host)
        .unwrap()
        .worker_token = None;
    combined.github.as_mut().unwrap().agents.key_path = Some("key.pem".into());
    let message = combined.check_mac_home("macos", true).unwrap_err();
    assert!(
        message.contains("worker_token") && message.contains("[github.agents] key_path"),
        "{message}"
    );
}

#[test]
fn unsupported_role_tool_is_refused() {
    let mut config = safe_config();
    let model_text = testing::full("yard.db").replace(
        "[roles.surveyor]\n",
        "[roles.surveyor]\nmodel = { model = \"grok-x\", family = \"family-a\" }\n",
    ) + "\n[harness.grok]\nprogram = \"grok\"\nmodels = [\"grok-\"]\n";
    let parsed = Config::parse(&model_text, Path::new(".")).unwrap();
    let role = config.roles.as_mut().unwrap().get_mut("surveyor").unwrap();
    role.model = parsed.roles.unwrap().remove("surveyor").unwrap().model;
    role.activations = true;
    role.account = Some("yard-role-surveyor".into());
    let error = config.check_mac_home("macos", true).unwrap_err();
    assert!(
        error.contains("grok") && error.contains("[roles.surveyor]"),
        "{error}"
    );
    let harness = config.harness.remove("grok").unwrap();
    config.harness.insert("antigravity".into(), harness);
    let error = config.check_mac_home("macos", true).unwrap_err();
    assert!(error.contains("antigravity"), "{error}");
}
