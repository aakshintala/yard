//! Whether a push edits a workflow, and whether it changes a workflow's
//! `permissions:` (`docs/design/identities.md`, section 5, D-161-1).
//!
//! A workflow path counts when its text at the head to be pushed differs
//! from its text at the remote branch's head and from its text at the newest
//! base commit the head descends from. That leaves out what is already pushed
//! and what a merge of the base brought, and still catches a merge whose
//! resolution changes a workflow. A path absent on one side differs from one
//! present.

use crate::ports::git::WorkflowFile;

/// The workflow paths a push changes, and of those the ones whose
/// `permissions:` change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowEdits {
    pub paths: Vec<String>,
    pub permissions: Vec<String>,
}

/// What `files` say a push of their head changes. A `permissions:` change is
/// the key added, changed or removed at any level, against both sides, or a
/// new file (absent on both), which takes the repo's default token
/// permissions when it names none. A file deleted whole changes none.
pub fn workflow_edits(files: &[WorkflowFile]) -> WorkflowEdits {
    let mut edits = WorkflowEdits::default();
    for file in files {
        if file.head == file.remote || file.head == file.base {
            continue;
        }
        edits.paths.push(file.path.clone());
        let Some(head) = &file.head else {
            continue;
        };
        let ours = Some(permissions(head));
        let side = |text: &Option<String>| text.as_deref().map(permissions);
        if ours != side(&file.remote) && ours != side(&file.base) {
            edits.permissions.push(file.path.clone());
        }
    }
    edits
}

/// Every `permissions:` key in a workflow's text, as the keys above it
/// joined by `.` and its value, each line trimmed: `permissions` for the
/// top level, `jobs.build.permissions` for a job's. Read line by line, by
/// indent: a block scalar's lines (`run: |`) are text, not keys, and a
/// comment is not part of a value.
fn permissions(text: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut keys: Vec<(usize, String)> = Vec::new();
    // The `permissions:` being read: its indent, path and value lines.
    let mut open: Option<(usize, String, Vec<String>)> = None;
    let mut scalar: Option<usize> = None;
    for line in text.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let indent = line.len() - line.trim_start_matches(' ').len();
        let content = uncomment(line).trim_end();
        if content.trim().is_empty() {
            continue;
        }
        if let Some(at) = scalar {
            if indent > at {
                continue;
            }
            scalar = None;
        }
        // A list item's mapping starts past its `- `.
        let (mut at, mut rest) = (indent, content.trim_start());
        while let Some(item) = rest.strip_prefix("- ") {
            let trimmed = item.trim_start();
            at += rest.len() - trimmed.len();
            rest = trimmed;
        }
        if let Some((key_at, path, mut value)) = open.take() {
            if at > key_at {
                value.push(rest.to_string());
                open = Some((key_at, path, value));
                continue;
            }
            found.push((path, value.join("\n")));
        }
        while keys.last().is_some_and(|(key_at, _)| *key_at >= at) {
            keys.pop();
        }
        let Some((key, value)) = key_value(rest) else {
            continue;
        };
        if key == "permissions" {
            let path = keys
                .iter()
                .map(|(_, key)| key.as_str())
                .chain(["permissions"])
                .collect::<Vec<_>>()
                .join(".");
            let first = match value.is_empty() {
                true => Vec::new(),
                false => vec![value.to_string()],
            };
            open = Some((at, path, first));
            continue;
        }
        if value.starts_with('|') || value.starts_with('>') {
            scalar = Some(at);
        }
        keys.push((at, key));
    }
    if let Some((_, path, value)) = open {
        found.push((path, value.join("\n")));
    }
    found.sort();
    found
}

/// `line` up to a comment: a `#` at its start or after a space, outside
/// quotes.
fn uncomment(line: &str) -> &str {
    let (mut single, mut double) = (false, false);
    let mut before = ' ';
    for (at, c) in line.char_indices() {
        match c {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '#' if !single && !double && before.is_whitespace() => return &line[..at],
            _ => {}
        }
        before = c;
    }
    line
}

/// A mapping line's key, unquoted, and its value: the key ends at the first
/// `:` followed by a space or the line's end, outside quotes.
fn key_value(line: &str) -> Option<(String, &str)> {
    let (mut single, mut double) = (false, false);
    let bytes = line.as_bytes();
    for (at, c) in line.char_indices() {
        match c {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            ':' if !single
                && !double
                && bytes
                    .get(at + 1)
                    .is_none_or(|next| next.is_ascii_whitespace()) =>
            {
                let key = line[..at].trim().trim_matches(['"', '\'']).to_string();
                return Some((key, line[at + 1..].trim()));
            }
            _ => {}
        }
    }
    None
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
        assert_eq!(edits(Some(CI), None, None).permissions.len(), 1);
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
    fn keys_are_read_with_their_path() {
        let job = "jobs:\n  build:\n    permissions:\n      contents: write\n  test:\n    steps:\n      - name: x\n        run: y\n";
        assert_eq!(
            permissions(job),
            [(
                "jobs.build.permissions".to_string(),
                "contents: write".to_string()
            )]
        );
        assert_eq!(
            permissions(CI),
            [("permissions".to_string(), "contents: read".to_string())]
        );
    }
}
