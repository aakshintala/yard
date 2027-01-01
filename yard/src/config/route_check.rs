//! `yard config check`'s per-repo lines: who takes each repo's CI wait, stall
//! and churn alerts while their `[alerts]` key is unset (t-1598, t-1719).
//!
//! Holds: the alert each repo gets and the list of them for a loaded config.
//! It does not compare routes with any earlier build: t-1064's one-time
//! comparison is gone, so a config that loads passes the check.
//!
//! Edit it for: the lines `yard config check` prints per repo
//! (`docs/design/parks/takers.md`, the pre-deploy check). The routes
//! themselves are `ParkRouting::taker_in`.

use super::Config;

/// Who takes one of the alerts that follow the repo's role, for one repo.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct RepoAlert {
    pub(crate) repo: String,
    /// The `[alerts]` key: `ci`, `stall` or `churn`.
    pub(crate) key: &'static str,
    pub(crate) role: String,
}

impl std::fmt::Display for RepoAlert {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {} alerts: {}", self.repo, self.key, self.role)
    }
}

/// The role that takes each repo's `ci`, `stall` and `churn` alerts, for each
/// of the three keys the config leaves unset.
pub(crate) fn repo_alerts(config: &Config) -> Vec<RepoAlert> {
    let routing = config.park_routing();
    let keys = [
        ("ci", &config.alerts.ci),
        ("stall", &config.alerts.stall),
        ("churn", &config.alerts.churn),
    ];
    let mut routes = Vec::new();
    for repo in config.repos.keys() {
        for (key, _) in keys.iter().filter(|(_, set)| set.is_none()) {
            routes.push(RepoAlert {
                repo: repo.clone(),
                key,
                role: routing.repo_role(repo).to_string(),
            });
        }
    }
    routes
}
