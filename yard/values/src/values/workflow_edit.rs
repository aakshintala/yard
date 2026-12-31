//! Whether a push edits a workflow, and whether its held head requires an
//! owner answer (`docs/design/identities.md`, section 5, D-161-1).
//!
//! A workflow path counts when its text at the head to be pushed differs
//! from its text at the remote branch's head and from its text at the newest
//! base commit the head descends from. That leaves out what is already pushed
//! and what a merge of the base brought, and still catches a merge whose
//! resolution changes a workflow. A path absent on one side differs from one
//! present. This module returns assessment values only: permission decisions,
//! questions and held-push effects stay with store and conductor.

use std::collections::{BTreeMap, BTreeSet};

use yaml_rust2::{Yaml, YamlLoader};

use crate::values::git::WorkflowFile;

/// The workflow paths a push changes, and those needing an owner answer,
/// with the two sides each path was compared on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowEdits {
    pub paths: Vec<String>,
    pub permissions: Vec<String>,
    pub changes: Vec<WorkflowChange>,
}

/// A workflow file a push changes: its text on the side the push is measured
/// against (the remote branch's, else the base branch's) and at the head to
/// be pushed, and whether it needs an owner answer. `None` is a side with
/// no file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowChange {
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub permissions: bool,
    /// Reasons the owner must review this file.
    pub reasons: Vec<WorkflowRisk>,
}

/// A risk identified during the workflow comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowRisk {
    Write { job: String, scope: String },
    Secret { job: String, name: String },
    Environment { job: String, name: String },
    Trigger(String),
    Default(String),
    Unknown,
}

/// Compare workflow changes for new risks or uncertain access. Deleted files
/// and read-only or narrowed changes do not require an owner answer.
pub fn workflow_edits(files: &[WorkflowFile]) -> WorkflowEdits {
    let mut edits = WorkflowEdits::default();
    for file in files {
        if file.head == file.remote || file.head == file.base {
            continue;
        }
        edits.paths.push(file.path.clone());
        // The question's comparison uses the remote file, or the base file
        // when the remote has none; the decision uses the same comparison.
        let reference = file.remote.as_ref().or(file.base.as_ref());
        let reasons = file.head.as_ref().map_or_else(Vec::new, |head| {
            needs_owner(reference.map(String::as_str), head)
        });
        let changed = !reasons.is_empty();
        if changed {
            edits.permissions.push(file.path.clone());
        }
        edits.changes.push(WorkflowChange {
            path: file.path.clone(),
            before: reference.cloned(),
            after: file.head.clone(),
            permissions: changed,
            reasons,
        });
    }
    edits
}

/// The workflow paths GitHub names when it refuses a push for want of the
/// `workflows` permission (`refusing to allow a GitHub App to create or update
/// workflow `.github/workflows/ci.yml` without `workflows` permission`), or
/// `None` when `message` is another failure. The case the blob compare lets
/// through: a branch that put a workflow back to the base branch's content
/// is not held, and its push can still be refused.
pub fn refused_for_workflows(message: &str) -> Option<Vec<String>> {
    if !message.contains("refusing to allow") || !message.contains("create or update workflow") {
        return None;
    }
    let mut paths = Vec::new();
    let mut rest = message;
    while let Some(at) = rest.find("`.github/workflows/") {
        let from = &rest[at + 1..];
        // An unterminated path ends the list: the message is still a refusal.
        let Some(end) = from.find('`') else {
            break;
        };
        paths.push(from[..end].to_string());
        rest = &from[end + 1..];
    }
    Some(paths)
}

/// One job's name, effective permissions (or repository default), and uses.
type JobAccess = (
    String,
    Option<BTreeMap<String, u8>>,
    BTreeMap<String, usize>,
);

/// Compare each job with the same job on the base. Unknown forms fail closed.
fn needs_owner(before: Option<&str>, after: &str) -> Vec<WorkflowRisk> {
    let parse = |text: &str| -> Option<Yaml> {
        let mut docs = YamlLoader::load_from_str(text).ok()?;
        if docs.len() != 1 || !matches!(docs[0], Yaml::Hash(_)) {
            return None;
        }
        Some(docs.remove(0))
    };
    let Some(after) = parse(after) else {
        return vec![WorkflowRisk::Unknown];
    };
    let before = match before {
        Some(text) => match parse(text) {
            Some(doc) => Some(doc),
            None => return vec![WorkflowRisk::Unknown],
        },
        None => None,
    };
    let key = |name: &str| Yaml::String(name.to_string());
    let jobs = |doc: &Yaml| -> Option<Vec<JobAccess>> {
        let root = doc.as_hash()?;
        let top = root.get(&key("permissions"));
        if let Some(block) = top {
            permissions(block)?;
        }
        let jobs = root.get(&key("jobs"))?.as_hash()?;
        if jobs.is_empty() {
            return None;
        }
        jobs.iter()
            .map(|(name, job)| {
                let name = name.as_str()?.to_string();
                let job = job.as_hash()?;
                let access = match job.get(&key("permissions")).or(top) {
                    Some(block) => Some(permissions(block)?),
                    None => None,
                };
                let mut risks = BTreeMap::new();
                if let Some(env) = root.get(&key("env")) {
                    collect_risks(env, &mut risks)?;
                }
                collect_risks(&Yaml::Hash(job.clone()), &mut risks)?;
                Some((name, access, risks))
            })
            .collect()
    };
    let Some(after_jobs) = jobs(&after) else {
        return vec![WorkflowRisk::Unknown];
    };
    let before_jobs = match before.as_ref() {
        Some(doc) => match jobs(doc) {
            Some(jobs) => jobs,
            None => return vec![WorkflowRisk::Unknown],
        },
        None => Vec::new(),
    };
    let mut old_triggers = BTreeSet::new();
    let mut new_triggers = BTreeSet::new();
    if before
        .as_ref()
        .is_some_and(|doc| triggers(doc, &mut old_triggers).is_none())
        || triggers(&after, &mut new_triggers).is_none()
    {
        return vec![WorkflowRisk::Unknown];
    }
    let mut reasons: Vec<WorkflowRisk> = new_triggers
        .difference(&old_triggers)
        .cloned()
        .map(WorkflowRisk::Trigger)
        .collect();
    for (name, access, risks) in after_jobs {
        let old = before_jobs.iter().find(|(n, _, _)| *n == name);
        for (risk, count) in risks {
            if count <= old.and_then(|(_, _, r)| r.get(&risk)).copied().unwrap_or(0) {
                continue;
            }
            if let Some(secret) = risk.strip_prefix("secret:") {
                reasons.push(WorkflowRisk::Secret {
                    job: name.clone(),
                    name: secret.to_string(),
                });
            } else if risk == "secrets:inherit" {
                reasons.push(WorkflowRisk::Secret {
                    job: name.clone(),
                    name: "inherit".to_string(),
                });
            } else if let Some(environment) = risk.strip_prefix("environment:") {
                reasons.push(WorkflowRisk::Environment {
                    job: name.clone(),
                    name: environment.to_string(),
                });
            }
        }
        let Some(access) = access else {
            reasons.push(WorkflowRisk::Default(name));
            continue;
        };
        for (scope, level) in access {
            if level == 0 || (level < 2 && scope != "id-token") {
                continue;
            }
            let previous = old
                .and_then(|(_, p, _)| p.as_ref())
                .and_then(|p| p.get(&scope))
                .copied()
                .unwrap_or(0);
            if level > previous {
                reasons.push(WorkflowRisk::Write {
                    job: name.clone(),
                    scope,
                });
            }
        }
    }
    reasons
}

fn permissions(value: &Yaml) -> Option<BTreeMap<String, u8>> {
    const SCOPES: &[&str] = &[
        "actions",
        "attestations",
        "checks",
        "contents",
        "deployments",
        "discussions",
        "id-token",
        "issues",
        "models",
        "packages",
        "pages",
        "pull-requests",
        "repository-projects",
        "security-events",
        "statuses",
    ];
    match value {
        Yaml::String(s) if s == "read-all" || s == "write-all" => Some(
            SCOPES
                .iter()
                .map(|scope| {
                    (
                        (*scope).to_string(),
                        if *scope == "id-token" && s == "read-all" {
                            0
                        } else if *scope == "models" || s == "read-all" {
                            1
                        } else {
                            2
                        },
                    )
                })
                .collect(),
        ),
        Yaml::Hash(map) => map
            .iter()
            .map(|(scope, level)| {
                let scope = scope.as_str()?;
                if !SCOPES.contains(&scope) {
                    return None;
                }
                let level = match level.as_str()? {
                    "none" => 0,
                    "read" if scope != "id-token" => 1,
                    "write" if scope != "models" => 2,
                    _ => return None,
                };
                Some((scope.to_string(), level))
            })
            .collect(),
        _ => None,
    }
}

fn collect_risks(value: &Yaml, risks: &mut BTreeMap<String, usize>) -> Option<()> {
    match value {
        Yaml::Hash(map) => {
            for (key, value) in map {
                let key = key.as_str()?;
                if key == "environment" {
                    *risks.entry(format!("environment:{value:?}")).or_default() += 1;
                }
                if key == "secrets" && value.as_str() == Some("inherit") {
                    *risks.entry("secrets:inherit".into()).or_default() += 1;
                }
                collect_risks(value, risks)?;
            }
        }
        Yaml::Array(values) => {
            for value in values {
                collect_risks(value, risks)?;
            }
        }
        Yaml::String(text) => {
            let regex = regex::Regex::new(r"(?i)\bsecrets\s*\.\s*([a-zA-Z_][a-zA-Z0-9_]*)").ok()?;
            let word = regex::Regex::new(r"(?i)\bsecrets\b").ok()?;
            for occurrence in word.find_iter(text) {
                let capture = regex.captures_at(text, occurrence.start())?;
                if capture.get(0)?.start() != occurrence.start() {
                    return None;
                }
                let name = capture[1].to_ascii_uppercase();
                if name != "GITHUB_TOKEN" {
                    *risks.entry(format!("secret:{name}")).or_default() += 1;
                }
            }
        }
        Yaml::BadValue => return None,
        _ => {}
    }
    Some(())
}

fn triggers(doc: &Yaml, risks: &mut BTreeSet<String>) -> Option<()> {
    let root = doc.as_hash()?;
    if root.contains_key(&Yaml::Boolean(true)) {
        return None;
    }
    let Some(on) = root.get(&Yaml::String("on".into())) else {
        return Some(());
    };
    let mut add = |name: &str| {
        if matches!(name, "pull_request_target" | "workflow_run") {
            risks.insert(name.to_string());
        }
    };
    match on {
        Yaml::String(name) => add(name),
        Yaml::Array(names) => {
            for name in names {
                add(name.as_str()?);
            }
        }
        Yaml::Hash(map) => {
            for name in map.keys() {
                add(name.as_str()?);
            }
        }
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CI: &str = "name: ci\non: push\npermissions:\n  contents: read\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: cargo test\n";

    fn file(head: Option<&str>, remote: Option<&str>, base: Option<&str>) -> WorkflowFile {
        WorkflowFile {
            path: ".github/workflows/ci.yml".to_string(),
            head: head.map(str::to_string),
            remote: remote.map(str::to_string),
            base: base.map(str::to_string),
        }
    }

    fn edits(head: Option<&str>, remote: Option<&str>, base: Option<&str>) -> WorkflowEdits {
        workflow_edits(&[file(head, remote, base)])
    }

    #[test]
    fn a_path_counts_only_when_it_differs_from_both_the_remote_and_the_base() {
        let changed = CI.replace("cargo test", "cargo test --all");
        // Unchanged from the base: no remote branch yet.
        assert_eq!(edits(Some(CI), None, Some(CI)), WorkflowEdits::default());
        // A fix round after the workflow push: the remote already holds it.
        assert_eq!(
            edits(Some(&changed), Some(&changed), Some(CI)),
            WorkflowEdits::default()
        );
        // A merge of the base that brings a workflow change.
        assert_eq!(
            edits(Some(&changed), Some(CI), Some(&changed)),
            WorkflowEdits::default()
        );
        // A merge whose resolution matches neither side.
        let resolved = CI.replace("cargo test", "cargo nextest run");
        let edit = edits(Some(&resolved), Some(CI), Some(&changed));
        assert_eq!(edit.paths, [".github/workflows/ci.yml"]);
        assert!(edit.permissions.is_empty());
    }

    #[test]
    fn a_deleted_workflow_is_an_edit_and_no_permissions_change() {
        let edit = edits(None, Some(CI), Some(CI));
        assert_eq!(edit.paths, [".github/workflows/ci.yml"]);
        assert!(edit.permissions.is_empty());
    }

    #[test]
    fn a_new_workflow_asks_with_or_without_a_permissions_key() {
        let bare = "on: push\njobs:\n  a:\n    runs-on: x\n";
        assert_eq!(edits(Some(bare), None, None).permissions.len(), 1);
        assert!(edits(Some(CI), None, None).permissions.is_empty());
    }

    #[test]
    fn a_permissions_change_at_any_level_asks() {
        let top = CI.replace("contents: read", "contents: write");
        assert_eq!(edits(Some(&top), Some(CI), Some(CI)).permissions.len(), 1);
        let removed = CI.replace("permissions:\n  contents: read\n", "");
        assert_eq!(edits(Some(&removed), None, Some(CI)).permissions.len(), 1);
        let job = CI.replace(
            "    runs-on: ubuntu-latest\n",
            "    runs-on: ubuntu-latest\n    permissions:\n      issues: write\n",
        );
        assert_eq!(edits(Some(&job), None, Some(CI)).permissions.len(), 1);
        let inline = CI.replace("permissions:\n  contents: read", "permissions: read-all");
        assert!(edits(Some(&inline), None, Some(CI)).permissions.is_empty());
    }

    #[test]
    fn other_edits_comments_and_script_text_are_no_permissions_change() {
        let commented = CI.replace("contents: read", "contents: read # least");
        let edit = edits(Some(&commented), None, Some(CI));
        assert_eq!(edit.paths.len(), 1);
        assert!(edit.permissions.is_empty());
        let script = CI.replace(
            "      - run: cargo test\n",
            "      - run: |\n          echo permissions: none\n",
        );
        assert!(edits(Some(&script), None, Some(CI)).permissions.is_empty());
    }

    #[test]
    fn every_changed_path_is_in_changes_and_only_the_permissions_ones_ask() {
        let steps = CI.replace("cargo test", "cargo test --all");
        let wider = CI.replace("contents: read", "contents: write");
        let mut app = file(Some(&wider), None, Some(CI));
        app.path = ".github/workflows/app.yml".to_string();
        let ci = file(Some(&steps), None, Some(CI));
        let mut gone = file(None, Some(CI), Some(CI));
        gone.path = ".github/workflows/old.yml".to_string();
        let edit = workflow_edits(&[app, ci, gone]);
        assert_eq!(edit.permissions, [".github/workflows/app.yml"]);
        let seen: Vec<_> = edit
            .changes
            .iter()
            .map(|c| (c.path.as_str(), c.permissions))
            .collect();
        assert_eq!(
            seen,
            [
                (".github/workflows/app.yml", true),
                (".github/workflows/ci.yml", false),
                (".github/workflows/old.yml", false)
            ]
        );
        assert_eq!(edit.changes[2].after, None);
        assert_eq!(edit.changes[2].before.as_deref(), Some(CI));
    }

    #[test]
    fn owner_is_asked_only_for_new_danger_or_uncertainty() {
        let asks = |before: &str, after: &str| {
            !edits(Some(after), Some(before), Some(before))
                .permissions
                .is_empty()
        };
        let base =
            "on: push\npermissions: {contents: read}\njobs: {build: {steps: [{run: echo ok}]}}";
        for after in [
            base.replace("contents: read", "contents: write"),
            base.replace("contents: read", "id-token: write"),
            base.replace("contents: read", "write-all"),
            base.replace("permissions: {contents: read}\n", ""),
            base.replace("echo ok", "\"echo ${{ secrets.DEPLOY_KEY }}\""),
            base.replace("echo ok", "\"echo ${{ secrets ['KEY'] }}\""),
            base.replace("echo ok", "\"echo ${{ toJSON(secrets) }}\""),
            base.replace("echo ok", "\"echo ${{ (secrets)['KEY'] }}\""),
            base.replace(
                "echo ok",
                "\"echo ${{ secrets.GITHUB_TOKEN }} ${{ toJSON(secrets) }}\"",
            ),
            base.replace("jobs:", "env: {TOKEN: \"${{ secrets.KEY }}\"}\njobs:"),
            base.replace("steps:", "secrets: inherit, steps:"),
            base.replace("steps:", "environment: production, steps:"),
            base.replace("on: push", "on: pull_request_target"),
            base.replace("on: push", "on: workflow_run"),
            base.replace("on: push", "true: pull_request_target"),
            "jobs: [".to_string(),
        ] {
            assert!(asks(base, &after), "{after}");
        }
        for after in [
            base.replace("contents: read", "contents: read, issues: read"),
            base.replace("build: {", "new_job: {steps: []}, build: {"),
            base.replace("echo ok", "\"echo ${{ secrets.GITHUB_TOKEN }}\""),
        ] {
            assert!(!asks(base, &after), "{after}");
        }
        let write = base.replace("contents: read", "contents: write");
        assert!(!asks(&write, base));
        assert!(asks(
            &write,
            &write.replace("build: {", "new_job: {}, build: {")
        ));
        let secret = base.replace("echo ok", "\"echo ${{ secrets.KEY }}\"");
        assert!(asks(
            &secret,
            &secret.replace("}]", "}, {run: \"echo ${{ secrets.KEY }}\"}]")
        ));
        assert!(edits(Some(base), None, None).permissions.is_empty());
    }

    #[test]
    fn a_push_refused_for_the_workflows_permission_is_known_and_names_its_paths() {
        let message = "git push failed: remote: refusing to allow a GitHub App to create or \
             update workflow `.github/workflows/ci.yml` without `workflows` permission";
        assert_eq!(
            refused_for_workflows(message),
            Some(vec![".github/workflows/ci.yml".to_string()])
        );
        assert_eq!(
            refused_for_workflows("git push failed: non-fast-forward"),
            None
        );
    }

    #[test]
    fn a_refusal_whose_path_is_unterminated_is_still_known() {
        let message = "git push failed: remote: refusing to allow a GitHub App to create or \
             update workflow `.github/workflows/ci.yml` and `.github/workflows/old.yml";
        assert_eq!(
            refused_for_workflows(message),
            Some(vec![".github/workflows/ci.yml".to_string()])
        );
    }

    #[test]
    fn head_permissions_are_checked_for_every_job() {
        for block in [
            "{}",
            "{contents: read}",
            "{contents: none}",
            "{contents: read, issues: none}",
            "{id-token: none, models: none}",
        ] {
            let head = format!(
                "permissions: {block}\njobs: {{a: {{runs-on: x}}, b: {{permissions: {block}}}}}\n"
            );
            assert!(
                edits(Some(&head), None, None).permissions.is_empty(),
                "{head}"
            );
        }
        for block in [
            "{unknown: none}",
            "{contents: write}",
            "write-all",
            "[broken]",
        ] {
            let head =
                format!("permissions: {{contents: read}}\njobs: {{a: {{permissions: {block}}}}}\n");
            assert_eq!(
                edits(Some(&head), None, None).permissions.len(),
                1,
                "{head}"
            );
        }
        for head in [
            "jobs: {a: {runs-on: x}}",
            "jobs: [",
            "permissions: {unknown: read}\njobs: {a: {permissions: {}}}",
        ] {
            assert_eq!(edits(Some(head), None, None).permissions.len(), 1, "{head}");
        }
        let default = "jobs: {a: {runs-on: x}}";
        assert!(
            edits(Some(CI), Some(default), Some(default))
                .permissions
                .is_empty()
        );
    }

    #[test]
    fn a_permissions_change_inside_a_flow_mapping_asks() {
        let flow = "on: push\njobs:\n  build: {runs-on: ubuntu-latest, permissions: {contents: read}, steps: [{run: echo ok}]}\n";
        let wider = flow.replace("contents: read", "contents: write");
        assert_eq!(
            edits(Some(&wider), Some(flow), Some(flow))
                .permissions
                .len(),
            1
        );
        let nested = "jobs: {build: {permissions: {contents: read}}}\n";
        let wider = nested.replace("read", "write");
        let edit = edits(Some(&wider), Some(nested), Some(nested));
        assert_eq!(edit.paths.len(), 1);
        assert_eq!(edit.permissions.len(), 1);
        // The same mapping written in block style is no change.
        let block = "jobs:\n  build:\n    permissions:\n      contents: read\n";
        assert!(
            edits(Some(block), Some(nested), Some(nested))
                .permissions
                .is_empty()
        );
    }

    #[test]
    fn a_fix_round_that_puts_the_bases_permissions_back_over_a_changed_remote_asks() {
        let remote = CI.replace("contents: read", "contents: write");
        let head = CI.replace("cargo test", "cargo test --all");
        let edit = edits(Some(&head), Some(&remote), Some(CI));
        assert_eq!(edit.paths.len(), 1);
        assert!(edit.permissions.is_empty());
        // Unchanged wider permissions do not require another owner answer.
        let kept = remote.replace("cargo test", "cargo test --all");
        assert!(
            edits(Some(&kept), Some(&remote), Some(CI))
                .permissions
                .is_empty()
        );
    }
}
