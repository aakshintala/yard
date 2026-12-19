//! `yard config check`: where every park reason goes under a config, set
//! beside where it went before parks followed the repo's role (t-1064,
//! D-1064-3).
//!
//! Holds: the reasons a park can have, the routes the code gave them before
//! `[repos.<name>] role`, and the comparison of both with a loaded config.
//!
//! Edit it for: what the pre-deploy route check reports (`docs/design/parks.md`,
//! section 2). The routes themselves are `ParkRouting::taker_in`.

use super::Config;

/// One reason on one repo whose route changed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Difference {
    pub repo: String,
    pub reason: String,
    pub before: String,
    pub now: String,
}

/// Every park reason, by its recorded name.
pub fn reasons() -> Vec<String> {
    let mut reasons: Vec<String> = crate::conductor::ParkReason::ALL
        .iter()
        .filter_map(|reason| serde_json::to_value(reason).ok())
        .filter_map(|name| name.as_str().map(str::to_string))
        .collect();
    reasons.push("spend.stopped".to_string());
    reasons
}

/// The role that took `reason` before parks followed the repo's role: the
/// role whose `parks` list held it, else the code's own default (the roles
/// it named by name), with a `spec_gap` of no role filer going to the triage
/// role.
fn before(config: &Config, reason: &str) -> String {
    let routing = config.park_routing();
    match reason {
        "host_fit" => return routing.alerts.host.first().to_string(),
        "workflow_edit" => {
            return routing
                .workflows
                .first()
                .cloned()
                .unwrap_or_else(|| crate::store::OWNER.to_string());
        }
        _ => {}
    }
    if let Some(role) = routing.parks.get(reason) {
        return role.clone();
    }
    match reason {
        "questions" | "spec_gap" | "surveyor" | "no_ci_job" | "cause_not_found" | "pr_closed"
        | "nothing_built" | "too_big" => "surveyor",
        "ci_missing" | "environment" | "denied" | "pass_failed" | "host_lost" | "ready_failed"
        | "evicted" => "switchyard",
        "merge_workflow" => "coordinator",
        _ => "flywheel",
    }
    .to_string()
}

/// Each reason on each configured repo whose taker under `config` is not the
/// role that took it before. Empty when routing is unchanged.
pub fn differences(config: &Config) -> Vec<Difference> {
    let routing = config.park_routing();
    let mut found = Vec::new();
    for repo in config.repos.keys() {
        for reason in reasons() {
            let before = before(config, &reason);
            let now = routing.taker_in(&reason, None, Some(repo));
            if before != now {
                found.push(Difference {
                    repo: repo.clone(),
                    reason,
                    before,
                    now,
                });
            }
        }
    }
    found
}

/// The report of [`differences`]: a line each, or the one line saying none.
pub fn report(config: &Config) -> (String, Vec<Difference>) {
    let found = differences(config);
    let checked = config.repos.len() * reasons().len();
    if found.is_empty() {
        let text = format!(
            "config ok: {checked} routes ({} repos, {} reasons) go where they went before the repo's role",
            config.repos.len(),
            reasons().len()
        );
        return (text, found);
    }
    let mut lines = vec![format!("{} of {checked} routes changed:", found.len())];
    for each in &found {
        lines.push(format!(
            "{} {}: before {}, now {}",
            each.repo, each.reason, each.before, each.now
        ));
    }
    (lines.join("\n"), found)
}
