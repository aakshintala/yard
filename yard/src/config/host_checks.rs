//! `[[repos.<name>.host_checks]]`: a check run before the merge on a named
//! host, for a ticket whose diff with main touches given paths (repos.md
//! section 2, t-917).

use serde::Deserialize;

use super::Glob;

/// One host check: `command` runs on `host`, in a scratch checkout of the
/// pushed head, when the PR's diff with main touches a file `paths` matches
/// and the ticket was built on another host.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostCheck {
    /// The check's name, as status and parks show it.
    pub name: String,
    /// The `[hosts.<name>]` it runs on.
    pub host: String,
    /// Globs matched against the paths the PR changes.
    pub paths: Vec<Glob>,
    /// The shell command, run from the checkout's root.
    pub command: String,
    /// Optional CI check that must pass before this check starts at wait_ci.
    #[serde(default)]
    pub after: Option<String>,
}

impl HostCheck {
    /// Whether a ticket built on `built_on` whose diff with main is
    /// `changed` runs this check: built elsewhere, and a path matches.
    pub(crate) fn applies(&self, built_on: &str, changed: &[String]) -> bool {
        self.host != built_on
            && changed
                .iter()
                .any(|path| super::glob::any_matches(&self.paths, path))
    }

    /// Checked at load: each field is given, and names are not repeated.
    pub(super) fn check_all(checks: &[HostCheck]) -> Result<(), String> {
        let mut seen = std::collections::BTreeSet::new();
        for check in checks {
            if check.name.trim().is_empty() {
                return Err("a host check has an empty name".to_string());
            }
            if !seen.insert(check.name.as_str()) {
                return Err(format!("host check {:?} is named twice", check.name));
            }
            if check.host.trim().is_empty() {
                return Err(format!("host check {:?} names no host", check.name));
            }
            if check.paths.is_empty() {
                return Err(format!("host check {:?} names no paths", check.name));
            }
            if check
                .after
                .as_ref()
                .is_some_and(|after| after.trim().is_empty())
            {
                return Err(format!("host check {:?} has an empty after", check.name));
            }
            if check.command.trim().is_empty() {
                return Err(format!("host check {:?} has an empty command", check.name));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::{Config, testing};

    fn with(checks: &str) -> String {
        let text = testing::full("yard.db");
        let set = text.replacen(
            "# host_checks = []\n",
            &format!("host_checks = {checks}\n"),
            1,
        );
        assert_ne!(set, text);
        set
    }

    /// The yard repo's own host check, as the example file gives it
    /// commented, loads and applies to an app change, the Rune pin and the
    /// lockfile, built elsewhere, and not to a change outside them.
    #[test]
    fn the_example_host_check_for_yards_own_repo_loads() {
        let line = include_str!("../../yard.example.toml")
            .lines()
            .find_map(|line| line.strip_prefix("#   host_checks = "))
            .expect("the example's host_checks line");
        let config = Config::parse(&with(line), Path::new("")).unwrap();
        let check = &config.repos["example/widgets"].host_checks[0];
        assert_eq!(check.host, "mac");
        assert!(
            check.command.contains("aarch64-apple-ios"),
            "{}",
            check.command
        );
        assert!(
            check.command.contains("cargo nextest run"),
            "{}",
            check.command
        );
        for path in ["app/src/ui.rs", "app/Cargo.toml", "Cargo.lock"] {
            assert!(check.applies("linux-a", &[path.to_string()]), "{path}");
        }
        assert!(!check.applies("linux-a", &["yard/src/lib.rs".to_string()]));
        assert!(!check.applies("mac", &["app/src/ui.rs".to_string()]));
    }

    /// The check INSTALL.md tells the operator to enable for yard's own repo
    /// is the example's, and enabled it loads and applies to an app change,
    /// the Rune pin and the lockfile built elsewhere, not to the rest.
    #[test]
    fn the_install_guide_enables_yards_own_host_check() {
        let guide = include_str!("../../deploy/INSTALL.md")
            .lines()
            .find(|line| line.starts_with("host_checks = [{ name = \"macos\""))
            .expect("the guide's host_checks line");
        let example = include_str!("../../yard.example.toml")
            .lines()
            .find_map(|line| line.strip_prefix("#   host_checks = "))
            .expect("the example's host_checks line");
        assert_eq!(guide.strip_prefix("host_checks = "), Some(example));
        let config = Config::parse(&with(example), Path::new("")).unwrap();
        let check = &config.repos["example/widgets"].host_checks[0];
        for path in ["app/src/ui.rs", "app/Cargo.toml", "Cargo.lock"] {
            assert!(check.applies("linux-a", &[path.to_string()]), "{path}");
        }
        assert!(!check.applies("linux-a", &["yard/src/lib.rs".to_string()]));
    }

    /// A repo's `host_checks` load from yard.toml, none by default, and a
    /// check applies to a ticket built elsewhere whose diff a glob matches.
    #[test]
    fn a_host_check_loads_and_applies_to_a_diff_built_elsewhere() {
        let config = Config::parse(&testing::full("yard.db"), Path::new("")).unwrap();
        assert!(config.repos["example/widgets"].host_checks.is_empty());
        let config = Config::parse(
            &with(
                r#"[{ name = "macos", host = "mac", paths = ["app/**", "Cargo.lock"], command = "cd app && cargo test" }]"#,
            ),
            Path::new(""),
        )
        .unwrap();
        let checks = &config.repos["example/widgets"].host_checks;
        assert_eq!(checks.len(), 1);
        let check = &checks[0];
        assert_eq!((check.name.as_str(), check.host.as_str()), ("macos", "mac"));
        assert_eq!(check.command, "cd app && cargo test");
        assert_eq!(check.after, None);
        let configured = Config::parse(&with(r#"[{ name = "macos", host = "mac", paths = ["app/**"], command = "make", after = "app" }]"#), Path::new("")).unwrap();
        assert_eq!(
            configured.repos["example/widgets"].host_checks[0]
                .after
                .as_deref(),
            Some("app")
        );
        let error = Config::parse(&with(r#"[{ name = "macos", host = "mac", paths = ["app/**"], command = "make", after = " " }]"#), Path::new("")).unwrap_err().to_string();
        assert!(error.contains("after"), "{error}");
        let app = [
            "yard/src/lib.rs".to_string(),
            "app/Sources/main.rs".to_string(),
        ];
        let lock = ["Cargo.lock".to_string()];
        let other = ["yard/src/lib.rs".to_string()];
        assert!(check.applies("linux-a", &app));
        assert!(check.applies("linux-a", &lock));
        assert!(!check.applies("linux-a", &other), "no path matches");
        assert!(!check.applies("mac", &app), "built on its own host");
    }

    /// A host check with a field missing, empty or unknown, or a name given
    /// twice, refuses the load, naming the repo's `host_checks`.
    #[test]
    fn a_host_check_missing_a_field_or_named_twice_refuses_the_load() {
        let good = r#"{ name = "macos", host = "mac", paths = ["app/**"], command = "make" }"#;
        for bad in [
            r#"[{ name = "", host = "mac", paths = ["app/**"], command = "make" }]"#.to_string(),
            r#"[{ name = "macos", host = " ", paths = ["app/**"], command = "make" }]"#.to_string(),
            r#"[{ name = "macos", host = "mac", paths = [], command = "make" }]"#.to_string(),
            r#"[{ name = "macos", host = "mac", paths = ["app/**"], command = "" }]"#.to_string(),
            format!("[{good}, {good}]"),
        ] {
            let error = Config::parse(&with(&bad), Path::new(""))
                .unwrap_err()
                .to_string();
            assert!(error.contains("host_checks"), "{bad}: {error}");
        }
        for bad in [
            r#"[{ name = "macos", paths = ["app/**"], command = "make" }]"#,
            r#"[{ name = "macos", host = "mac", paths = ["app/**"], command = "make", when = "always" }]"#,
        ] {
            assert!(Config::parse(&with(bad), Path::new("")).is_err(), "{bad}");
        }
    }
}
