//! Park routing configuration and rules for choosing a taker. Edit this module
//! when routing configuration or the choice of a park's taker changes.

use std::collections::BTreeMap;

use super::super::{Activating, OWNER};

/// Whether a role may be placed on a machine other than `yardd`'s own: the
/// one gate that config load, placement and route binding all ask. It is off
/// in every build that is not a test; ticket t-2838 removes it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RemoteRoles(bool);

impl RemoteRoles {
    pub fn is_on(self) -> bool {
        self.0
    }

    #[cfg(any(test, feature = "test-support"))]
    pub const ON: RemoteRoles = RemoteRoles(true);
}

/// What the default table needs from config: the roles in config order, the
/// reasons a role's `parks` list moves to it, and the holders of the
/// `workflows` grant in config order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParkRouting {
    /// Whether approved outside drafts queue a service-only posting attempt.
    pub outside_posts: bool,
    /// Where the skill packs are kept, with `[skills]`.
    pub skills: Option<crate::store::SkillPacks>,
    pub remote_roles: RemoteRoles,
    /// Local role runner and each role's configured default placement.
    pub role_host: String,
    pub role_hosts: BTreeMap<String, String>,
    pub roles: Vec<String>,
    /// The roles with a table in `[roles]` or `roles.d`, in name order: the
    /// only ones a card to the owner names (console-api.md, "Alerts a role
    /// acts on"). A built-in name with no table is not one.
    pub set_up: Vec<String>,
    pub parks: BTreeMap<String, String>,
    pub workflows: Vec<String>,
    /// The role `[tickets] unknown_filer` names: it takes the missing-part
    /// note of a ticket whose filer is not a configured role
    /// (`docs/design/descriptions.md`, section 3).
    pub unknown_filer: String,
    /// The role that reads the owner's reply to a post from `yardd` when no
    /// role takes the ticket's open park: `[console] yardd_replies_to`, and
    /// when that is not set `unknown_filer` (console-api.md Amendment 14).
    pub yardd_replies_to: Option<String>,
    /// The role the app's reports go to: `[console] app_reports`. With
    /// none, `yardd` refuses them.
    pub app_reports: Option<String>,
    /// `[alerts]`: the role each alert a role acts on goes to, and when the
    /// owner gets it instead (console-api.md Amendment 15).
    pub alerts: crate::values::routing::Alerts,
    /// `[questions]`: the role a question of each kind parks for.
    pub questions: crate::values::routing::Questions,
    /// Each role's ratifier, as the opener resolved it (roles.md section 2b).
    pub ratifiers: BTreeMap<String, String>,
    /// `[console] workflow_diff_max_lines`: the lines of a workflow file's
    /// diff a permissions question draws first.
    pub workflow_diff_max_lines: usize,
    /// Roles with `activations` on and no `max_tokens_per_day`: a role's
    /// tag of one is refused (console-api.md, "Changes to the board"), and
    /// a role's post to one starts no activation (console-api.md, ticket 21).
    pub unbudgeted: Vec<String>,
    /// Roles with a `max_tokens_per_day`, whether or not `activations` is on.
    /// Their unstarted posts are forgotten when the store opens.
    pub budgeted: Vec<String>,
    /// Roles `yardd` starts activations for: those with `activations`
    /// on. A role with it off is a long session.
    pub starting: Vec<String>,
    /// `[console] triage`: the role that places threads and opens streams
    /// beside the owner (console-api.md, "Pieces of work and streams").
    pub triage: String,
    /// Each configured repo's triage role as the opener resolved it: it
    /// triages the repo's imported issues and takes its milestone asks
    /// (order.md section 7). Read it through [`ParkRouting::repo_triage`].
    pub repo_triage: BTreeMap<String, String>,
    /// Each configured repo's `[repos.<name>] role`: the taker of a park on
    /// a ticket of that repo that no fixed route or `parks` list takes
    /// (parks.md section 2, D-1064-1).
    pub repo_roles: BTreeMap<String, String>,
    /// The roles with `activations` on, a charter and a model, and what the
    /// store needs of each (`docs/design/roles.md`, sections 3 and 5).
    pub activating: BTreeMap<String, Activating>,
    /// Each configured role's `attach_stale_secs` (section 8).
    pub attach_stale_secs: BTreeMap<String, u64>,
    /// Each role's charter file, as `[roles.<name>] charter` resolves it: a
    /// decision whose body is a diff of one is a charter edit (section 2b).
    pub charters: BTreeMap<String, std::path::PathBuf>,
    /// `[roles] standup_chair` and `standup_wait_minutes` (roles.md
    /// section 4).
    pub standup: crate::values::routing::Standup,
    /// `[roles] sweep_minutes` and `sweep_max_members` (roles.md section 2a).
    pub sweep: crate::values::routing::Sweep,
}

impl Default for ParkRouting {
    /// The routing of a store opened with no config: it knows no role, so
    /// nothing in it is sent to one.
    fn default() -> ParkRouting {
        ParkRouting {
            skills: None,
            outside_posts: false,
            remote_roles: RemoteRoles::default(),
            role_host: String::new(),
            role_hosts: BTreeMap::new(),
            roles: Vec::new(),
            set_up: Vec::new(),
            parks: BTreeMap::new(),
            workflows: Vec::new(),
            unknown_filer: String::new(),
            yardd_replies_to: None,
            app_reports: None,
            alerts: crate::values::routing::Alerts::default(),
            questions: crate::values::routing::Questions::default(),
            ratifiers: BTreeMap::new(),
            workflow_diff_max_lines: crate::values::constants::DEFAULT_WORKFLOW_DIFF_MAX_LINES,
            unbudgeted: Vec::new(),
            budgeted: Vec::new(),
            starting: Vec::new(),
            triage: String::new(),
            repo_triage: BTreeMap::new(),
            repo_roles: BTreeMap::new(),
            activating: BTreeMap::new(),
            attach_stale_secs: BTreeMap::new(),
            charters: BTreeMap::new(),
            standup: crate::values::routing::Standup::default(),
            sweep: crate::values::routing::Sweep::default(),
        }
    }
}

impl ParkRouting {
    /// The role that triages `repo`'s imported issues, as the opener resolved
    /// it; `triage` for a repo the config does not name (D-741-1).
    pub fn repo_triage(&self, repo: &str) -> &str {
        self.repo_triage.get(repo).unwrap_or(&self.triage)
    }

    /// The role that owns `repo`: its `[repos.<name>] role`, else the role
    /// that triages it.
    pub fn repo_role(&self, repo: &str) -> &str {
        match self.repo_roles.get(repo) {
            Some(role) => role,
            None => self.repo_triage(repo),
        }
    }

    /// The taker of a park with `reason` on a ticket of `repo` that
    /// `filed_by` filed (parks.md section 2, D-1064-1), in this order:
    ///
    /// 1. a fixed route: `host_fit` to `[alerts] host`, `workflow_edit` to
    ///    the first holder of the `workflows` grant (`owner` with none);
    /// 2. for `spec_gap`, the filer when it is the repo's role;
    /// 3. the role whose `parks` list holds the reason;
    /// 4. the repo's role, `[repos.<name>] role`.
    ///
    /// A park of a repo the config does not name, which no step above
    /// takes, is the owner's. A `question`'s `[questions]` route is read
    /// before this, in [`Store::park_taker`](super::super::Store::park_taker).
    pub fn taker_in(&self, reason: &str, filed_by: Option<&str>, repo: Option<&str>) -> String {
        let owner = repo.and_then(|repo| self.repo_roles.get(repo));
        match reason {
            // models.md M6: the host's harness refusals are the host
            // role's to cure.
            "host_fit" => return self.alerts.host.first().to_string(),
            // A permission, not a choice of role (identities.md).
            "workflow_edit" => {
                return self
                    .workflows
                    .first()
                    .map_or(OWNER, String::as_str)
                    .to_string();
            }
            // review-rounds.md, section 1d: the filer can rule, while it
            // still owns the repo; else the `parks` list and the repo's role
            // decide as for any reason.
            "spec_gap" => {
                if let Some(filer) = filed_by
                    .filter(|filer| owner.is_some_and(|o| o == filer) && self.is_role(filer))
                {
                    return filer.to_string();
                }
            }
            _ => {}
        }
        if let Some(role) = self.parks.get(reason) {
            return role.clone();
        }
        owner.map_or(OWNER, String::as_str).to_string()
    }

    /// [`ParkRouting::taker_in`], with a `question` park's `[questions]`
    /// route read first: the role `[questions]` names for the question's
    /// `kind`, then the same rule as any park (`docs/design/pipeline.md`,
    /// section 2). The one routing [`Store::park_taker`](super::super::Store::park_taker) and
    /// `yard config check` share.
    pub fn taker(
        &self,
        reason: &str,
        filed_by: Option<&str>,
        question_kind: Option<&str>,
        repo: Option<&str>,
    ) -> String {
        if reason == "question"
            && let Some(role) = question_kind.and_then(|kind| self.questions.role(kind))
        {
            return role.to_string();
        }
        self.taker_in(reason, filed_by, repo)
    }

    fn is_role(&self, name: &str) -> bool {
        self.roles.iter().any(|role| role == name)
    }
}
