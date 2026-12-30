//! Who takes what `yardd` routes by role name: the roles `[alerts]` names
//! for each alert and condition, the role `[questions]` names for each
//! question kind, and each role's ratifier (yard#650). No role is built in:
//! an unset route goes to the chief or to `[tickets] unknown_filer`'s role
//! (D-1708-1), and a name that is not a configured role fails the load.

use super::Config;

pub use crate::values::authority::RoleList;

pub use crate::values::routing::{Alerts, Questions, RepoOf};

impl Config {
    /// Who ratifies a major decision of each role's own area when `--to` is
    /// left out (roles.md section 2b): its `ratifier`, else the chief. A
    /// chief that sets none has none, and with no chief neither has a role
    /// that sets none.
    pub(crate) fn ratifiers(&self) -> std::collections::BTreeMap<String, String> {
        let chief = self.chief();
        self.role_names()
            .into_iter()
            .filter_map(|name| {
                let unset = || chief.filter(|chief| *chief != name).map(String::from);
                let ratifier = self.role(name).ratifier.or_else(unset)?;
                Some((name.to_string(), ratifier))
            })
            .collect()
    }
}

/// Why `config` routes something to a role it does not configure: an
/// `[alerts]` or `[questions]` key, or a ratifier that is no role or the
/// role itself.
pub(super) fn check(config: &Config) -> Result<(), String> {
    let roles = config.role_names();
    for (key, list) in config.alerts.roles() {
        if let Some(role) = list
            .names()
            .iter()
            .find(|role| !roles.contains(&role.as_str()))
        {
            return Err(format!(
                "[alerts] {key} = {role:?} names no configured role"
            ));
        }
    }
    for kind in ["design", "process", "tools"] {
        if let Some(role) = config.questions.role(kind)
            && !roles.contains(&role)
        {
            return Err(format!(
                "[questions] {kind} = {role:?} names no configured role"
            ));
        }
    }
    for (name, role) in config.roles.iter().flatten() {
        match role.ratifier.as_deref() {
            Some(ratifier) if ratifier == name => {
                return Err(format!(
                    "[roles.{name}] ratifier = {ratifier:?} is the role itself: a role never \
                     ratifies its own decision"
                ));
            }
            Some(ratifier) if !roles.contains(&ratifier) => {
                return Err(format!(
                    "[roles.{name}] ratifier = {ratifier:?} names no configured role"
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::config::testing;

    fn parse(extra: &str) -> Result<Config, String> {
        let text = format!("{}\n{extra}", testing::full("yard.db"));
        testing::parse(&text, Path::new("")).map_err(|error| error.to_string())
    }

    #[test]
    fn an_unset_alert_goes_to_its_repos_role_or_the_unknown_filer() {
        let config = parse("").unwrap();
        let alerts = &config.alerts;
        let of = |name: &str| {
            alerts.condition(name, |of| match of {
                RepoOf::Repo(repo) => format!("role-of-{repo}"),
                RepoOf::Ticket(ticket) => format!("role-of-the-repo-of-{ticket}"),
            })
        };
        for name in ["main:r", "release:r"] {
            assert_eq!(of(name), Some(RoleList::of(&["role-of-r"])));
        }
        for name in ["stall:t-1", "churn:t-1"] {
            assert_eq!(of(name), Some(RoleList::of(&["role-of-the-repo-of-t-1"])));
        }
        for name in [
            "quota:build",
            "idle:box",
            "github",
            "host:box:disk",
            "fit:build",
            "github:r",
            "ci-queued:r",
            "yardd:cpu",
            "session-log:surveyor",
        ] {
            assert_eq!(of(name), Some(RoleList::of(&["surveyor"])));
        }
        assert_eq!(of("ci:r"), Some(RoleList::of(&["role-of-r"])));
        assert_eq!(of("other:x"), None);
        let outside = alerts.outside_main(|| "role-of-r".to_string());
        assert_eq!(outside, "role-of-r");
        assert_eq!(config.questions, Questions::default());
        let ratifiers = config.ratifiers();
        assert_eq!(ratifiers["surveyor"], "flywheel");
        assert_eq!(ratifiers["flywheel"], "surveyor");
        assert_eq!(ratifiers["switchyard"], "surveyor");
    }

    /// A missing role log must reach the same operator as yardd's CPU alert.
    #[test]
    fn missing_session_logs_follow_the_yardd_override_including_copies() {
        let config =
            parse("[alerts]\nhost = \"switchyard\"\nyardd = [\"surveyor\", \"flywheel\"]\n")
                .unwrap();
        let alerts = &config.alerts;
        let expected = Some(RoleList::of(&["surveyor", "flywheel"]));
        assert_eq!(
            alerts.condition("session-log:switchyard", |_| unreachable!()),
            expected
        );
        assert_eq!(alerts.condition("yardd:cpu", |_| unreachable!()), expected);
    }

    /// D-1156-1: the example names both ratifiers, each in its role's
    /// file, and they resolve as written.
    #[test]
    fn the_example_makes_coordinator_and_design_ratify_each_other() {
        let example = include_str!("../../yard.example.toml");
        let mut text = String::from("[roles]\nstandup_chair = \"coordinator\"\n");
        for line in example.lines() {
            let Some(rest) = line.strip_prefix("# roles.d/") else {
                continue;
            };
            if let Some((name, setting)) = rest.split_once(".toml: ratifier = ") {
                text.push_str(&format!("\n[roles.{name}]\nratifier = {setting}\n"));
            }
        }
        let ratifiers = parse(&text).unwrap().ratifiers();
        assert_eq!(ratifiers["coordinator"], "design");
        assert_eq!(ratifiers["design"], "coordinator");
    }

    #[test]
    fn roles_named_otherwise_take_each_alert_question_and_ratification() {
        let config = parse(
            "[roles]\nstandup_chair = \"ops\"\n\n[roles.ops]\nratifier = \"design\"\n\n[roles.pace]\n\n[roles.design]\n\
             ratifier = \"pace\"\n\n[alerts]\nmain = \"pace\"\nrelease = [\"pace\", \"ops\"]\n\
             quota = \"pace\"\nci = \"ops\"\nfit = \"design\"\ngithub = [\"ops\"]\n\
             host = \"ops\"\ncheck_outside_main = \"design\"\n\n\
             [questions]\ndesign = \"design\"\nprocess = \"pace\"\ntools = \"ops\"\n",
        )
        .unwrap();
        let alerts = &config.alerts;
        let of = |name: &str| alerts.condition(name, |_| "switchyard".to_string());
        assert_eq!(of("main:r"), Some(RoleList::of(&["pace"])));
        let release = of("release:r").unwrap();
        assert_eq!(
            (release.first(), release.rest()),
            ("pace", &["ops".to_string()][..])
        );
        assert_eq!(of("quota:build").unwrap().first(), "pace");
        assert_eq!(of("ci:r").unwrap().first(), "ops");
        assert_eq!(of("fit:build").unwrap().first(), "design");
        assert_eq!(of("host:box:disk").unwrap().first(), "ops");
        assert_eq!(of("session-log:pace").unwrap().first(), "ops");
        assert_eq!(of("github"), Some(RoleList::of(&["ops"])));
        assert_eq!(alerts.outside_main(|| "switchyard".to_string()), "design");
        assert_eq!(config.questions.role("design"), Some("design"));
        assert_eq!(config.questions.role("process"), Some("pace"));
        assert_eq!(config.questions.role("tools"), Some("ops"));
        let ratifiers = config.ratifiers();
        assert_eq!(ratifiers["ops"], "design");
        assert_eq!(ratifiers["design"], "pace");
        assert!(
            !ratifiers.contains_key("pace"),
            "no ratifier: --to is needed"
        );
        let routing = config.park_routing();
        assert_eq!(routing.questions, config.questions);
        assert_eq!(routing.ratifiers, ratifiers);
    }

    #[test]
    fn a_role_named_twice_in_a_list_counts_once() {
        let config = parse("[alerts]\nmain = [\"flywheel\", \"flywheel\"]\n").unwrap();
        assert_eq!(config.alerts.main, Some(RoleList::of(&["flywheel"])));
        let config = parse(
            "[roles.ops]\n\n[alerts]\nmain = [\"flywheel\", \"ops\", \"flywheel\", \"ops\"]\n",
        )
        .unwrap();
        let main = config.alerts.main.unwrap();
        assert_eq!(main.names(), ["flywheel", "ops"]);
        assert_eq!(
            main.value(),
            toml::Value::Array(vec!["flywheel".into(), "ops".into()])
        );
    }

    #[test]
    fn a_route_to_an_unconfigured_role_fails_the_load() {
        for (extra, expect) in [
            (
                "[alerts]\nmain = \"nobody\"\n",
                "[alerts] main = \"nobody\" names no configured role",
            ),
            (
                "[alerts]\ngithub = [\"switchyard\", \"nobody\"]\n",
                "[alerts] github = \"nobody\" names no configured role",
            ),
            ("[alerts]\nfit = \"nobody\"\n", "[alerts] fit = \"nobody\""),
            (
                "[alerts]\ncheck_outside_main = \"nobody\"\n",
                "[alerts] check_outside_main = \"nobody\"",
            ),
            ("[alerts]\nquota = []\n", "an empty list names no role"),
            (
                "[questions]\ntools = \"nobody\"\n",
                "[questions] tools = \"nobody\" names no configured role",
            ),
            (
                "[questions]\nlegal = \"surveyor\"\n",
                "unknown field `legal`",
            ),
            (
                "[roles.ops]\nratifier = \"nobody\"\n",
                "[roles.ops] ratifier = \"nobody\" names no configured role",
            ),
            (
                "[roles.surveyor]\nratifier = \"surveyor\"\n",
                "[roles.surveyor] ratifier = \"surveyor\" is the role itself",
            ),
        ] {
            let error = parse(extra).unwrap_err();
            assert!(error.contains(expect), "{extra}: {error}");
        }
    }
}
