//! `yard config check`: where every park reason goes under a config, set
//! beside where it went before parks followed the repo's role (t-1064,
//! D-1064-3), and who takes each repo's CI wait, stall and churn alerts while
//! their `[alerts]` key is unset (t-1598, t-1719).
//!
//! Holds: the reasons a park can have, the routes the code gave them before
//! `[repos.<name>] role`, and the comparison of both with a loaded config.
//!
//! Edit it for: what the pre-deploy route check reports (`docs/design/parks.md`,
//! section 2). The routes themselves are `ParkRouting::taker_in`.

use super::Config;

/// One reason on one repo whose route changed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Difference {
    pub(crate) repo: String,
    pub(crate) reason: String,
    /// What of the park the route turned on, when it did: the filer of a
    /// `spec_gap`, the kind of a `question`.
    pub(crate) case: Option<String>,
    pub(crate) before: String,
    pub(crate) now: String,
}

/// Every park reason, by its recorded name.
pub(crate) fn reasons() -> Vec<String> {
    let mut reasons: Vec<String> = crate::conductor::ParkReason::ALL
        .iter()
        .filter_map(|reason| serde_json::to_value(reason).ok())
        .filter_map(|name| name.as_str().map(str::to_string))
        .collect();
    reasons.push("spend.stopped".to_string());
    reasons
}

/// One way a reason reaches a taker: the filer of the ticket and the kind of
/// the question, where the route reads them.
struct Case {
    filer: Option<String>,
    kind: Option<&'static str>,
    label: Option<String>,
}

/// The cases of `reason` the route can tell apart: a `spec_gap` or `questions`
/// park by who filed the ticket (none, or each configured role), a `question`
/// park by its kind; any other reason has the one case.
fn cases(config: &Config, reason: &str) -> Vec<Case> {
    let mut cases = vec![Case {
        filer: None,
        kind: None,
        label: None,
    }];
    match reason {
        "spec_gap" | "questions" => {
            for role in config.role_names() {
                cases.push(Case {
                    filer: Some(role.to_string()),
                    kind: None,
                    label: Some(format!("filed by {role}")),
                });
            }
        }
        "question" => {
            for kind in crate::store::QUESTION_KINDS {
                cases.push(Case {
                    filer: None,
                    kind: Some(kind),
                    label: Some(format!("a {kind} question")),
                });
            }
        }
        _ => {}
    }
    cases
}

/// The role that took `reason` on `repo` before parks followed the repo's
/// role, as `ParkRouting::taker_in` and `Store::park_taker` had it:
///
/// 1. a `question` went to the role `[questions]` names for its kind, else,
///    when no `parks` list held `question`, to the kind's own role;
/// 2. the role whose `parks` list held the reason, except for `spec_gap` and
///    `host_fit`;
/// 3. else the code's own default: `questions` to its filer when that is a
///    role; `spec_gap` to its filer when that is a role, else the repo's
///    triage role; `too_big` to the repo's triage role (its
///    `[repos.<repo>.import] triage`, else `[console] triage`); and for the
///    rest the roles it named by name.
fn before(config: &Config, repo: &str, reason: &str, case: &Case) -> String {
    let routing = config.park_routing();
    let is_role = |name: &str| routing.roles.iter().any(|role| role == name);
    let triage = config
        .repos
        .get(repo)
        .and_then(|settings| settings.import.triage.as_deref())
        .unwrap_or_else(|| config.triage());
    let triage = Some(triage).filter(|triage| is_role(triage));
    let filer = case.filer.as_deref().filter(|filer| is_role(filer));
    if reason == "question"
        && let Some(kind) = case.kind
    {
        if let Some(role) = routing.questions.role(kind) {
            return role.to_string();
        }
        if !routing.parks.contains_key(reason) {
            match kind {
                "design" => return "surveyor".to_string(),
                "process" => return "flywheel".to_string(),
                "tools" => return "switchyard".to_string(),
                _ => {}
            }
        }
    }
    // Added after the repo's role (t-1260): it had no route before, so it
    // goes where it goes now.
    if reason == "plan_review" {
        return routing.taker(reason, None, None, Some(repo));
    }
    if !matches!(reason, "spec_gap" | "host_fit")
        && let Some(role) = routing.parks.get(reason)
    {
        return role.clone();
    }
    match reason {
        "questions" => filer.unwrap_or("surveyor"),
        "spec_gap" => filer.or(triage).unwrap_or("surveyor"),
        "too_big" => triage.unwrap_or("surveyor"),
        "surveyor" | "no_ci_job" | "cause_not_found" | "pr_closed" | "nothing_built" => "surveyor",
        "ci_missing" | "environment" | "denied" | "pass_failed" | "host_lost" | "ready_failed"
        | "evicted" => "switchyard",
        "host_fit" => routing.alerts.host.first(),
        "workflow_edit" => routing
            .workflows
            .first()
            .map_or(crate::store::OWNER, String::as_str),
        "merge_workflow" => "coordinator",
        _ => "flywheel",
    }
    .to_string()
}

/// Each reason, in each case it can differ by, on each configured repo whose
/// taker under `config` is not the role that took it before. Empty when
/// routing is unchanged.
pub(crate) fn differences(config: &Config) -> Vec<Difference> {
    let routing = config.park_routing();
    let mut found = Vec::new();
    for repo in config.repos.keys() {
        for reason in reasons() {
            for case in cases(config, &reason) {
                let before = before(config, repo, &reason, &case);
                let now = routing.taker(&reason, case.filer.as_deref(), case.kind, Some(repo));
                if before != now {
                    found.push(Difference {
                        repo: repo.clone(),
                        reason: reason.clone(),
                        case: case.label,
                        before,
                        now,
                    });
                }
            }
        }
    }
    found
}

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

/// The report of [`differences`]: a line each, or the one line saying none.
pub(crate) fn report(config: &Config) -> (String, Vec<Difference>) {
    let found = differences(config);
    let checked: usize = reasons()
        .iter()
        .map(|reason| cases(config, reason).len())
        .sum::<usize>()
        * config.repos.len();
    if found.is_empty() {
        let text = format!(
            "config ok: {checked} routes ({} repos, {} reasons, by filer and question kind) go where they went before the repo's role",
            config.repos.len(),
            reasons().len()
        );
        return (text, found);
    }
    let mut lines = vec![format!("{} of {checked} routes changed:", found.len())];
    for each in &found {
        lines.push(format!(
            "{} {}{}: before {}, now {}",
            each.repo,
            each.reason,
            each.case
                .as_ref()
                .map_or(String::new(), |case| format!(" ({case})")),
            each.before,
            each.now
        ));
    }
    (lines.join("\n"), found)
}
