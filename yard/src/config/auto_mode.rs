//! `[roles] auto_mode_rules`: the owner's Claude Code `autoMode` rules file,
//! what config load requires of it, and the settings every activation on
//! Claude is launched with, built from it and the authority file
//! (`docs/design/roles.md`, section 1, and `docs/design/harness.md`, "An
//! activation's launch").

use std::path::Path;

use serde_json::{Map, Value};

use super::authority::Authority;

/// The line the authority file follows in the reviewer's environment entry.
pub(crate) const AUTHORITY_LEAD: &str = "The owner's authority file, verbatim:";

/// The `autoMode` keys whose value, where given, is a list of strings.
const LISTS: [&str; 4] = ["environment", "allow", "soft_deny", "hard_deny"];

/// The rules file's `autoMode` object, read now, or why it is not one: the
/// file is unreadable, not JSON, has no `autoMode` object, or a list in it
/// is not a list of strings. The error names the file.
pub(crate) fn rules(path: &Path) -> Result<Map<String, Value>, String> {
    let named = |why: String| format!("[roles] auto_mode_rules {}: {why}", path.display());
    let text = std::fs::read_to_string(path).map_err(|error| named(error.to_string()))?;
    let value: Value =
        serde_json::from_str(&text).map_err(|error| named(format!("not valid JSON: {error}")))?;
    let Some(Value::Object(rules)) = value.get("autoMode") else {
        return Err(named("has no autoMode object".into()));
    };
    for key in LISTS {
        match rules.get(key) {
            None => {}
            Some(Value::Array(items)) if items.iter().all(Value::is_string) => {}
            Some(_) => return Err(named(format!("autoMode.{key} is not a list of strings"))),
        }
    }
    Ok(rules.clone())
}

/// Why the files do not hold, if they do not. `activating` names a role that
/// starts activations, which needs the authority file; `on_claude` one of
/// those that can reach Claude Code, which needs the rules file too, set and
/// holding rules. With no such role the file is not needed.
pub(super) fn check(
    authority: &Authority,
    activating: Option<&str>,
    on_claude: Option<&str>,
) -> Result<(), String> {
    let Some(role) = activating else {
        return Ok(());
    };
    if authority.path.is_none() {
        return Err(format!(
            "[roles] authority is not set, and role {role} starts activations: each \
             activation's auto-mode reviewer is given the authority file (docs/design/roles.md, \
             section 1)"
        ));
    }
    let Some(role) = on_claude else {
        return Ok(());
    };
    let Some(path) = &authority.auto_mode_rules else {
        return Err(format!(
            "[roles] auto_mode_rules is not set, and role {role} starts activations: every \
             activation is launched with the owner's auto-mode rules (docs/design/roles.md, \
             section 1)"
        ));
    };
    rules(path).map(|_| ())
}

/// The settings an activation on Claude is launched with, as JSON text:
/// the rules file's `autoMode`, read now, with the authority file, read now
/// and whole, as one more `environment` entry after [`AUTHORITY_LEAD`].
pub(crate) fn settings(authority: &Authority) -> Result<String, String> {
    let path =
        (authority.auto_mode_rules.as_deref()).ok_or("[roles] auto_mode_rules is not set")?;
    let mut rules = rules(path)?;
    let text = authority.read()?;
    let environment = rules
        .entry("environment")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Value::Array(entries) = environment {
        entries.push(Value::String(format!("{AUTHORITY_LEAD}\n\n{text}")));
    }
    let mut settings = Map::new();
    settings.insert("autoMode".into(), Value::Object(rules));
    Ok(Value::Object(settings).to_string())
}

#[cfg(test)]
mod tests {
    use super::super::{Config, testing};
    use super::*;

    /// A config with `roles` as its `[roles]` keys and a coordinator whose
    /// `activations` is `activations`.
    fn load(dir: &Path, roles: &str, activations: bool) -> Result<Config, String> {
        let charter = format!("# Coordinator\n{}", testing::MAY_DECIDE);
        std::fs::write(dir.join("charter.md"), charter).unwrap();
        let text = format!(
            "{}\n[roles]\n{roles}\n[roles.coordinator]\ncharter = \"charter.md\"\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
             activations = {activations}\n",
            testing::full("yard.db")
        );
        crate::config::testing::parse(&text, dir).map_err(|error| error.to_string())
    }

    const AUTHORITY: &str = "authority = \"authority.md\"\n";

    #[test]
    fn the_rules_file_loads_and_fails_load_when_unset_missing_malformed_or_without_auto_mode() {
        let dir = crate::testing::TempDir::new("auto-mode", "load");
        testing::authority_file(dir.path());
        let file = testing::rules_file(dir.path());
        let named = format!("{AUTHORITY}auto_mode_rules = \"auto-mode.json\"\n");
        let config = load(dir.path(), &named, true).unwrap();
        assert_eq!(config.authority.auto_mode_rules, Some(file));
        // Unset while a role activates: the error names the key.
        let error = load(dir.path(), AUTHORITY, true).unwrap_err();
        assert!(
            error.contains("[roles] auto_mode_rules is not set"),
            "{error}"
        );
        assert!(error.contains("coordinator"), "{error}");
        // Missing, not JSON, no autoMode object, a list of the wrong kind:
        // each error names the file.
        let rules = |name: &str, text: Option<&str>| {
            if let Some(text) = text {
                std::fs::write(dir.path().join(name), text).unwrap();
            }
            let keys = format!("{AUTHORITY}auto_mode_rules = {name:?}\n");
            load(dir.path(), &keys, true).unwrap_err()
        };
        let error = rules("gone.json", None);
        assert!(
            error.contains("auto_mode_rules") && error.contains("gone.json"),
            "{error}"
        );
        let error = rules("bad.json", Some("{\"autoMode\": "));
        assert!(
            error.contains("bad.json") && error.contains("not valid JSON"),
            "{error}"
        );
        let error = rules("none.json", Some("{\"permissions\": {}}"));
        assert!(
            error.contains("none.json") && error.contains("no autoMode object"),
            "{error}"
        );
        let error = rules("list.json", Some("{\"autoMode\": []}"));
        assert!(error.contains("no autoMode object"), "{error}");
        let error = rules("items.json", Some("{\"autoMode\": {\"allow\": [1]}}"));
        assert!(
            error.contains("autoMode.allow is not a list of strings"),
            "{error}"
        );
        let error = load(dir.path(), "auto_mode_rules = 3\n", true).unwrap_err();
        assert!(error.contains("[roles] auto_mode_rules is"), "{error}");
    }

    #[test]
    fn rules_without_an_authority_file_fail_load_naming_authority() {
        let dir = crate::testing::TempDir::new("auto-mode", "no-authority");
        testing::rules_file(dir.path());
        let error = load(dir.path(), "auto_mode_rules = \"auto-mode.json\"\n", true).unwrap_err();
        assert!(error.contains("[roles] authority is not set"), "{error}");
        // The check of its own, for a role that activates with no charter
        // check before it.
        let authority = Authority {
            auto_mode_rules: Some(dir.path().join("auto-mode.json")),
            ..Authority::default()
        };
        let error = check(&authority, Some("coordinator"), None).unwrap_err();
        assert!(error.contains("[roles] authority is not set"), "{error}");
        assert!(error.contains("starts activations"), "{error}");
    }

    #[test]
    fn the_rules_are_needed_only_for_a_role_that_can_reach_claude_code() {
        let dir = crate::testing::TempDir::new("auto-mode", "reach");
        testing::authority_file(dir.path());
        let charter = format!("# Coordinator\n{}", testing::MAY_DECIDE);
        std::fs::write(dir.path().join("charter.md"), charter).unwrap();
        let load = |table: &str| {
            let text = format!(
                "{}\n[roles]\n{AUTHORITY}[roles.coordinator]\ncharter = \"charter.md\"\n{table}",
                testing::full("yard.db")
            );
            crate::config::testing::parse(&text, dir.path())
                .map(|_| ())
                .map_err(|error| error.to_string())
        };
        let fiber = "{ model = \"fiber/x\", effort = \"medium\", family = \"family-b\" }";
        let claude = "{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }";
        // No Claude model: the rules are not asked for, and what refuses the
        // role is its tool.
        let error = load(&format!("model = {fiber}\n")).unwrap_err();
        assert!(error.contains("runs on fiber"), "{error}");
        assert!(!error.contains("auto_mode_rules"), "{error}");
        // Claude only as a fallback, or only on owner threads.
        let thread = "{ model = \"claude-thread\", effort = \"medium\", family = \"family-a\" }";
        for table in [
            format!("model = [{fiber}, {claude}]\n"),
            format!(
                "model = {fiber}\n[roles.coordinator.owner_threads]\nstart = \"sonnet\"\n\
                 sonnet = {thread}\n"
            ),
        ] {
            let error = load(&table).unwrap_err();
            assert!(
                error.contains("[roles] auto_mode_rules is not set"),
                "{table}: {error}"
            );
        }
        let authority = Authority {
            path: Some(testing::authority_file(dir.path())),
            ..Authority::default()
        };
        assert_eq!(check(&authority, Some("coordinator"), None), Ok(()));
    }

    #[test]
    fn with_no_activating_role_neither_file_is_needed() {
        let dir = crate::testing::TempDir::new("auto-mode", "no-activation");
        testing::authority_file(dir.path());
        // The coordinator's activations are off: no rules, and a missing
        // rules file is not read.
        load(dir.path(), AUTHORITY, false).unwrap();
        let gone = format!("{AUTHORITY}auto_mode_rules = \"gone.json\"\n");
        load(dir.path(), &gone, false).unwrap();
        // No role table at all: neither key.
        Config::parse(&testing::full("yard.db"), dir.path()).unwrap();
        // A chartered role with activations off, both keys absent.
        load(dir.path(), "", false).unwrap();
        assert_eq!(check(&Authority::default(), None, None), Ok(()));
    }

    #[test]
    fn the_settings_hold_the_rules_and_the_whole_authority_file_read_now() {
        let dir = crate::testing::TempDir::new("auto-mode", "settings");
        let authority = Authority {
            path: Some(testing::authority_file(dir.path())),
            auto_mode_rules: Some(testing::rules_file(dir.path())),
            ..Authority::default()
        };
        let read = |authority: &Authority| -> Value {
            serde_json::from_str(&settings(authority).unwrap()).unwrap()
        };
        let built = read(&authority);
        assert_eq!(
            built["autoMode"]["allow"],
            serde_json::json!(["RULES-ALLOW-1207"])
        );
        assert_eq!(
            built["autoMode"]["environment"],
            serde_json::json!([
                "RULES-ENV-1207",
                format!("{AUTHORITY_LEAD}\n\n## Kept for the owner\n\n- Credentials.\n")
            ])
        );
        // The owner's edit is in the next launch's settings.
        std::fs::write(authority.path.as_ref().unwrap(), "## Edited\n").unwrap();
        let built = read(&authority);
        assert_eq!(
            built["autoMode"]["environment"][1],
            format!("{AUTHORITY_LEAD}\n\n## Edited\n")
        );
        // Rules with no environment list get one, holding the authority.
        std::fs::write(
            authority.auto_mode_rules.as_ref().unwrap(),
            "{\"autoMode\":{\"allow\":[\"A\"]},\"model\":\"x\"}",
        )
        .unwrap();
        let built = read(&authority);
        assert_eq!(
            built["autoMode"]["environment"].as_array().unwrap().len(),
            1
        );
        // Only the rules' autoMode is taken.
        assert_eq!(built.as_object().unwrap().len(), 1, "{built}");
    }
}
