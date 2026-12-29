//! Who takes what `yardd` routes by role name: the roles `[alerts]` names
//! for each alert and condition, the role `[questions]` names for each
//! question kind, and each role's ratifier (yard#650). No role is built in:
//! an unset route goes to the chief or to `[tickets] unknown_filer`'s role
//! (D-1708-1), and a name that is not a configured role fails the load.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer};

use super::Config;

/// One role or a list of roles, as an `[alerts]` key takes them. The first
/// takes the alert; each of the others gets a copy, and the copy is closed
/// with the alert. A role named twice counts once. Empty is a key the file
/// leaves out, until the load fills it ([`Alerts::fill`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoleList(Vec<String>);

impl RoleList {
    pub fn of(names: &[&str]) -> RoleList {
        RoleList(names.iter().map(|name| name.to_string()).collect())
    }

    /// The role that takes the alert, or `""` for a key not filled.
    pub(crate) fn first(&self) -> &str {
        self.0.first().map_or("", String::as_str)
    }

    /// The roles sent the same.
    pub(crate) fn rest(&self) -> &[String] {
        self.0.get(1..).unwrap_or_default()
    }

    pub(crate) fn names(&self) -> &[String] {
        &self.0
    }

    /// The list as the file writes it: a name alone, or an array of names.
    pub(crate) fn value(&self) -> toml::Value {
        match self.0.as_slice() {
            [name] => toml::Value::String(name.clone()),
            names => toml::Value::Array(names.iter().cloned().map(toml::Value::String).collect()),
        }
    }
}

impl PartialEq<&str> for RoleList {
    fn eq(&self, other: &&str) -> bool {
        self.0.len() == 1 && self.0[0] == *other
    }
}

impl<'de> Deserialize<'de> for RoleList {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<RoleList, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum OneOrMany {
            One(String),
            Many(Vec<String>),
        }
        let listed = match OneOrMany::deserialize(deserializer)
            .map_err(|_| D::Error::custom("a role's name or a list of role names"))?
        {
            OneOrMany::One(name) => vec![name],
            OneOrMany::Many(names) => names,
        };
        // A role named twice takes one alert and one copy.
        let mut names: Vec<String> = Vec::with_capacity(listed.len());
        for name in listed {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if names.is_empty() {
            return Err(D::Error::custom("an empty list names no role"));
        }
        Ok(RoleList(names))
    }
}

/// `[alerts]` (console-api.md Amendment 15): the roles each alert and
/// condition from `yardd` goes to, and how long it may go unanswered by its
/// role before the owner gets it. A key that says nothing of when it is unset
/// then goes to the chief, or with no chief to `[tickets] unknown_filer`'s
/// role.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alerts {
    /// A host is down, and its disk, memory and harness conditions.
    #[serde(default)]
    pub host: RoleList,
    /// GitHub does not answer for a repo.
    #[serde(default)]
    pub github_repo: RoleList,
    /// A required check has been queued too long.
    #[serde(default)]
    pub ci_queued: RoleList,
    /// A role reached its day's token cap.
    #[serde(default)]
    pub token_cap: RoleList,
    /// An activation ended badly twice.
    #[serde(default)]
    pub activation_failed: RoleList,
    /// A repo's main is red (`main:<repo>`). Unset, the repo's role.
    #[serde(default)]
    pub main: Option<RoleList>,
    /// A repo's release run is red (`release:<repo>`). Unset, the repo's
    /// role.
    #[serde(default)]
    pub release: Option<RoleList>,
    /// A run of one of a repo's `alert_workflows` failed
    /// (`workflow:<repo>:<workflow>:<run>.<attempt>`). Unset, the repo's role.
    #[serde(default)]
    pub workflow_failed: Option<RoleList>,
    /// A provider's quota holds tickets (`quota:<kind>`).
    #[serde(default)]
    pub quota: RoleList,
    /// A ticket of the repo has waited too long on its checks
    /// (`ci:<repo>`). Unset, the repo's role.
    #[serde(default)]
    pub ci: Option<RoleList>,
    /// No host can run a step's harness (`fit:<step>`). Unset, `host`'s.
    #[serde(default)]
    pub fit: Option<RoleList>,
    /// Who takes `yardd:memory` and `yardd:cpu` (parks.md section 1).
    /// Unset, `host`'s.
    #[serde(default)]
    pub yardd: Option<RoleList>,
    /// GitHub does not answer at all (`github`).
    #[serde(default)]
    pub github: RoleList,
    /// A check outside a repo's `main_checks` failed on main. Unset, the
    /// repo's role.
    #[serde(default)]
    pub check_outside_main: Option<RoleList>,
    /// A claimed ticket or open PR has had no event for 45 minutes
    /// (`stall:<ticket>`, pipeline.md "The watch"). Unset, the role of the
    /// ticket's repo.
    #[serde(default)]
    pub stall: Option<RoleList>,
    /// A ticket parks for the same reason twice, or merges main 3 times with
    /// no green head (`churn:<ticket>`). Unset, the role of the ticket's
    /// repo.
    #[serde(default)]
    pub churn: Option<RoleList>,
    /// A host has free lanes while placeable tickets wait (`idle:<host>`).
    #[serde(default)]
    pub idle: RoleList,
    /// Minutes an alert may go unanswered by its role before the owner gets
    /// it. At least 1.
    #[serde(default = "owner_after_minutes")]
    pub owner_after_minutes: u32,
    /// Minutes a role counts as present after its last `yard wait` ended or
    /// its last write, and every role after `yardd` starts. At least 1.
    #[serde(default = "present_minutes")]
    pub present_minutes: u32,
}

impl Default for Alerts {
    fn default() -> Alerts {
        Alerts {
            host: RoleList::default(),
            github_repo: RoleList::default(),
            ci_queued: RoleList::default(),
            token_cap: RoleList::default(),
            activation_failed: RoleList::default(),
            main: None,
            release: None,
            workflow_failed: None,
            quota: RoleList::default(),
            ci: None,
            fit: None,
            yardd: None,
            github: RoleList::default(),
            check_outside_main: None,
            stall: None,
            churn: None,
            idle: RoleList::default(),
            owner_after_minutes: owner_after_minutes(),
            present_minutes: present_minutes(),
        }
    }
}

/// What names the repo a condition is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoOf<'a> {
    /// The repo itself, by name.
    Repo(&'a str),
    /// A ticket of the repo, by id.
    Ticket(&'a str),
}

impl Alerts {
    /// Send each alert whose key the file leaves out to `role`. The keys
    /// that follow the repo's role, or `host`, stay unset.
    pub(crate) fn fill(&mut self, role: &str) {
        for list in [
            &mut self.host,
            &mut self.github_repo,
            &mut self.ci_queued,
            &mut self.token_cap,
            &mut self.activation_failed,
            &mut self.quota,
            &mut self.github,
            &mut self.idle,
        ] {
            if list.0.is_empty() {
                *list = RoleList::of(&[role]);
            }
        }
    }

    /// Each role key with its roles, as the config names them.
    pub(crate) fn roles(&self) -> Vec<(&'static str, &RoleList)> {
        let mut roles = vec![
            ("host", &self.host),
            ("github_repo", &self.github_repo),
            ("ci_queued", &self.ci_queued),
            ("token_cap", &self.token_cap),
            ("activation_failed", &self.activation_failed),
            ("quota", &self.quota),
            ("github", &self.github),
            ("idle", &self.idle),
        ];
        let optional = [
            ("main", &self.main),
            ("release", &self.release),
            ("workflow_failed", &self.workflow_failed),
            ("ci", &self.ci),
            ("check_outside_main", &self.check_outside_main),
            ("fit", &self.fit),
            ("yardd", &self.yardd),
            ("stall", &self.stall),
            ("churn", &self.churn),
        ];
        roles.extend(
            optional
                .into_iter()
                .filter_map(|(key, list)| Some((key, list.as_ref()?))),
        );
        roles
    }

    /// The roles condition `name` goes to, or `None` for a condition no
    /// key routes: the owner takes it. `repo_role` names the role of the
    /// repo a condition is about, which takes `main:<repo>`,
    /// `release:<repo>`, `merge-stall:<repo>`, `workflow:<repo>:...`, `ci:<repo>`, `stall:<ticket>`
    /// and `churn:<ticket>` when their key is unset.
    pub(crate) fn condition(
        &self,
        name: &str,
        repo_role: impl FnOnce(RepoOf<'_>) -> String,
    ) -> Option<RoleList> {
        let (kind, rest) = name.split_once(':').unwrap_or((name, ""));
        let list = match kind {
            "github" if rest.is_empty() => &self.github,
            "github" => &self.github_repo,
            "ci-queued" => &self.ci_queued,
            "host" => &self.host,
            "fit" => self.fit.as_ref().unwrap_or(&self.host),
            "yardd" => self.yardd.as_ref().unwrap_or(&self.host),
            "ci" => return Some(of_repo(&self.ci, || repo_role(RepoOf::Repo(rest)))),
            "main" => return Some(of_repo(&self.main, || repo_role(RepoOf::Repo(rest)))),
            "release" => return Some(of_repo(&self.release, || repo_role(RepoOf::Repo(rest)))),
            "merge-stall" => return Some(of_repo(&None, || repo_role(RepoOf::Repo(rest)))),
            "workflow" => {
                let repo = rest.split(':').next().unwrap_or_default();
                return Some(of_repo(&self.workflow_failed, || {
                    repo_role(RepoOf::Repo(repo))
                }));
            }
            "quota" => &self.quota,
            "stall" => return Some(of_repo(&self.stall, || repo_role(RepoOf::Ticket(rest)))),
            "churn" => return Some(of_repo(&self.churn, || repo_role(RepoOf::Ticket(rest)))),
            "idle" => &self.idle,
            _ => return None,
        };
        Some(list.clone())
    }

    /// The roles told of a failed check outside the `main_checks` of the
    /// repo whose role is `repo_role`.
    pub(crate) fn outside_main(&self, repo_role: impl FnOnce() -> String) -> RoleList {
        of_repo(&self.check_outside_main, repo_role)
    }
}

/// The roles a repo's own alert goes to: its key's when set, else the
/// repo's role alone.
fn of_repo(key: &Option<RoleList>, repo_role: impl FnOnce() -> String) -> RoleList {
    key.clone().unwrap_or_else(|| RoleList(vec![repo_role()]))
}

fn owner_after_minutes() -> u32 {
    60
}

fn present_minutes() -> u32 {
    20
}

/// `[questions]` (pipeline.md section 2): the role a job's question of each
/// kind parks for, ahead of a `parks` list holding `question` and the
/// ticket's repo's role. The kinds are fixed; naming another fails the load.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Questions {
    pub design: Option<String>,
    pub process: Option<String>,
    pub tools: Option<String>,
}

impl Questions {
    /// The role `[questions]` names for `kind`, if it names one.
    pub(crate) fn role(&self, kind: &str) -> Option<&str> {
        let role = match kind {
            "design" => &self.design,
            "process" => &self.process,
            "tools" => &self.tools,
            _ => return None,
        };
        role.as_deref()
    }
}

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
