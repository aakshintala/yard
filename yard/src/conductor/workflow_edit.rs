//! Whether a push edits a workflow, and whether its held head requires an
//! owner answer (`docs/design/identities.md`, section 5, D-161-1).
//!
//! A workflow path counts when its text at the head to be pushed differs
//! from its text at the remote branch's head and from its text at the newest
//! base commit the head descends from. That leaves out what is already pushed
//! and what a merge of the base brought, and still catches a merge whose
//! resolution changes a workflow. A path absent on one side differs from one
//! present.

use yaml_rust2::{Yaml, YamlLoader};

use crate::ports::git::WorkflowFile;

/// The workflow paths a push changes, and those needing an owner answer,
/// with the two sides each path was compared on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct WorkflowEdits {
    pub(crate) paths: Vec<String>,
    pub(crate) permissions: Vec<String>,
    pub(crate) changes: Vec<WorkflowChange>,
}

/// A workflow file a push changes: its text on the side the push is measured
/// against (the remote branch's, else the base branch's) and at the head to
/// be pushed, and whether it needs an owner answer. `None` is a side with
/// no file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkflowChange {
    pub(crate) path: String,
    pub(crate) before: Option<String>,
    pub(crate) after: Option<String>,
    pub(crate) permissions: bool,
}

/// What `files` say a push of their head changes. A remaining workflow
/// requires an answer unless every job's effective permissions are explicitly
/// at most `contents: read`. A file deleted whole requires none.
pub(crate) fn workflow_edits(files: &[WorkflowFile]) -> WorkflowEdits {
    let mut edits = WorkflowEdits::default();
    for file in files {
        if file.head == file.remote || file.head == file.base {
            continue;
        }
        edits.paths.push(file.path.clone());
        // The question's comparison uses the remote file, or the base file
        // when the remote has none; the decision itself uses only the head.
        let reference = file.remote.as_ref().or(file.base.as_ref());
        let changed = file.head.as_ref().is_some_and(|head| !read_only(head));
        if changed {
            edits.permissions.push(file.path.clone());
        }
        edits.changes.push(WorkflowChange {
            path: file.path.clone(),
            before: reference.cloned(),
            after: file.head.clone(),
            permissions: changed,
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
pub(crate) fn refused_for_workflows(message: &str) -> Option<Vec<String>> {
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

/// Whether every job has explicit access no greater than contents: read.
fn read_only(text: &str) -> bool {
    let Ok(documents) = YamlLoader::load_from_str(text) else {
        return false;
    };
    let [Yaml::Hash(root)] = documents.as_slice() else {
        return false;
    };
    let key = |name: &str| Yaml::String(name.to_string());
    let valid = |value: &Yaml| match value {
        Yaml::String(word) => matches!(word.as_str(), "read-all" | "write-all"),
        Yaml::Hash(map) => map.iter().all(|(scope, level)| {
            let Some(scope) = scope.as_str() else {
                return false;
            };
            let Some(level) = level.as_str() else {
                return false;
            };
            match scope {
                "id-token" => matches!(level, "none" | "write"),
                "models" => matches!(level, "none" | "read"),
                "actions"
                | "attestations"
                | "checks"
                | "contents"
                | "deployments"
                | "discussions"
                | "issues"
                | "packages"
                | "pages"
                | "pull-requests"
                | "repository-projects"
                | "security-events"
                | "statuses" => matches!(level, "none" | "read" | "write"),
                _ => false,
            }
        }),
        _ => false,
    };
    let safe = |value: &Yaml| {
        valid(value)
            && matches!(value, Yaml::Hash(map) if map.iter().all(|(scope, level)| {
                level.as_str() == Some("none")
                    || (scope.as_str() == Some("contents") && level.as_str() == Some("read"))
            }))
    };
    let top = root.get(&key("permissions"));
    if top.is_some_and(|value| !valid(value)) {
        return false;
    }
    let Some(Yaml::Hash(jobs)) = root.get(&key("jobs")) else {
        return false;
    };
    !jobs.is_empty()
        && jobs.iter().all(|(name, job)| {
            if name.as_str().is_none() {
                return false;
            }
            let Yaml::Hash(job) = job else { return false };
            job.get(&key("permissions")).or(top).is_some_and(safe)
        })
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
        assert_eq!(edits(Some(&inline), None, Some(CI)).permissions.len(), 1);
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
            "{issues: read}",
            "{unknown: none}",
            "{contents: write}",
            "read-all",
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
            "permissions: {contents: read}\njobs: {a: {}, b: {permissions: {issues: read}}}",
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
        // Even unchanged wider permissions require an owner answer.
        let kept = remote.replace("cargo test", "cargo test --all");
        assert_eq!(
            edits(Some(&kept), Some(&remote), Some(CI))
                .permissions
                .len(),
            1
        );
    }
}
