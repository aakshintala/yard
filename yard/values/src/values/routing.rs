//! Passive routing inputs and shared fallback rules; configuration validation stays in yard.

pub use crate::values::authority::{RepoOf, RoleList};
use serde::Deserialize;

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

impl Alerts {
    /// Send each alert whose key the file leaves out to `role`. The keys
    /// that follow the repo's role, or `host`, stay unset.
    pub fn fill(&mut self, role: &str) {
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
            if list.names().is_empty() {
                *list = RoleList::of(&[role]);
            }
        }
    }

    /// Each role key with its roles, as the config names them.
    pub fn roles(&self) -> Vec<(&'static str, &RoleList)> {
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
    pub fn condition(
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
            "yardd" | "session-log" => self.yardd.as_ref().unwrap_or(&self.host),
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
    pub fn outside_main(&self, repo_role: impl FnOnce() -> String) -> RoleList {
        of_repo(&self.check_outside_main, repo_role)
    }
}

/// The roles a repo's own alert goes to: its key's when set, else the
/// repo's role alone.
fn of_repo(key: &Option<RoleList>, repo_role: impl FnOnce() -> String) -> RoleList {
    key.clone().unwrap_or_else(|| RoleList::of(&[&repo_role()]))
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
    pub fn role(&self, kind: &str) -> Option<&str> {
        let role = match kind {
            "design" => &self.design,
            "process" => &self.process,
            "tools" => &self.tools,
            _ => return None,
        };
        role.as_deref()
    }
}

/// The default `[roles] standup_wait_minutes`.
pub const DEFAULT_STANDUP_WAIT_MINUTES: u64 = 30;

/// `[roles] standup_chair` and `standup_wait_minutes` (roles.md section 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standup {
    /// The role that chairs the stand-up. Unset, config load makes it the
    /// only configured role, refuses two or more, and leaves it empty, no
    /// chair, when no role has a table.
    pub chair: String,
    /// Minutes after the stand-up opens that the chair's activation starts
    /// though the others have not all ended.
    pub wait_minutes: u64,
}

impl Default for Standup {
    fn default() -> Standup {
        Standup {
            chair: String::new(),
            wait_minutes: DEFAULT_STANDUP_WAIT_MINUTES,
        }
    }
}

/// The default `[roles] sweep_patient_minutes`.
const DEFAULT_SWEEP_PATIENT_MINUTES: u64 = 60;

/// The default `[roles] sweep_max_members`.
pub const DEFAULT_SWEEP_MAX_MEMBERS: usize = 10;

/// `[roles] sweep_minutes`, `sweep_max_members` and `sweep_patient_minutes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sweep {
    /// Minutes between boundaries, counted on the clock. 0, the value of a
    /// config without the key, is no shared sweep: alerts and timed
    /// reminders keep a ten-minute sweep each, and an event reminder or a
    /// stopped ticket starts its run at once.
    pub minutes: u64,
    /// The most members one run takes; the rest go to more runs at the same
    /// boundary.
    pub max_members: usize,
    /// How long patient members wait before they start a run by themselves.
    /// 0 makes none patient.
    pub patient_minutes: u64,
}

impl Default for Sweep {
    fn default() -> Sweep {
        Sweep {
            minutes: 0,
            max_members: DEFAULT_SWEEP_MAX_MEMBERS,
            patient_minutes: DEFAULT_SWEEP_PATIENT_MINUTES,
        }
    }
}
