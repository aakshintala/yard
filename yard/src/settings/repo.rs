//! The `[repos.<name>]` side of operating settings (`docs/design/settings.md`,
//! Repo settings): who may set a repo's key, what the other repo keys are
//! refused with, the bound on a subject template, and `--dry-run`'s lines.
//!
//! Holds: the ownership rule, the repo rules `yard set` never changes, the
//! CI skip markers, and the classification of every repo config key.
//!
//! Edit it for: A repo key changing group.

use crate::config::Config;
use crate::config::live::key_name;

/// The repo's rules (`docs/design/repo-policy.md`, section 3): `yard set`
/// never changes them.
const RULES: [&str; 11] = [
    "required_checks",
    "added_checks",
    "review",
    "merge_approval",
    "no_ci",
    "check",
    "check_build",
    "check_test",
    "check_tests",
    "merge_check",
    "host_checks",
];

/// The CI skip markers a subject template may not hold.
const SKIP_MARKERS: [&str; 5] = [
    "[skip ci]",
    "[ci skip]",
    "[no ci]",
    "[skip actions]",
    "[actions skip]",
];

/// `repos.<repo>.<field>` as its repo and field, for a repo the file has.
/// A repo's name may hold a `.`, so the longest of the file's that fits.
pub(super) fn split<'a>(file: &Config, name: &'a str) -> Option<(&'a str, &'a str)> {
    let rest = name.strip_prefix("repos.")?;
    file.repos
        .keys()
        .filter(|repo| {
            rest.strip_prefix(repo.as_str())
                .is_some_and(|field| field.starts_with('.'))
        })
        .map(|repo| repo.len())
        .max()
        .map(|end| (&rest[..end], &rest[end + 1..]))
}

/// Why `name`, a key of a repo the file has that is not on the list, is
/// refused.
pub(super) fn refusal(name: &str, field: &str) -> String {
    let top = field.split('.').next().unwrap_or(field);
    if RULES.contains(&top) {
        return format!(
            "{name} is one of the repo's rules: yard set never changes it \
             (yard/docs/design/repo-policy.md section 3)"
        );
    }
    format!(
        "{name} is not an operating setting: it is the chief's to change in the file. \
         yard set takes {} (settings.md)",
        super::LIST
    )
}

/// A role sets the keys of the repo it owns and no other's, under every
/// `enforce` value; admin and the owner set any repo's.
pub(super) fn owned(file: &Config, name: &str, repo: &str, by: &str) -> Result<(), String> {
    if crate::store::holds_settings(by) || file.repo_role(repo) == Some(by) {
        return Ok(());
    }
    Err(format!(
        "{name}: {by} does not own {repo}, so this is the chief's to change in the file \
         (settings.md)"
    ))
}

/// A `pr_title` or `commit_message`: a template that parses and asks GitHub
/// to skip no check.
pub(super) fn template(name: &str, value: &toml::Value) -> Result<(), String> {
    let Some(text) = value.as_str() else {
        return Err(format!("{name} is a string, such as \"{{title}}\""));
    };
    crate::subjects::Subject::parse(text).map_err(|why| format!("{name}: {why}"))?;
    // As `Subject::render` writes it: each run of whitespace one space.
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = line.to_lowercase();
    if let Some(marker) = SKIP_MARKERS.iter().find(|marker| line.contains(*marker)) {
        return Err(format!("{name} may not hold {marker}: it skips CI"));
    }
    let skips = |line: &str| {
        let compact: String = line.split_whitespace().collect();
        compact.eq_ignore_ascii_case("skip-checks:true")
    };
    if text.lines().any(skips) || skips(&line) {
        return Err(format!(
            "{name} may not hold a `skip-checks: true` line: it skips CI"
        ));
    }
    Ok(())
}

/// `repos."<repo>".<field>`, as a TOML assignment names it.
pub(super) fn toml_name(repo: &str, field: &str) -> String {
    format!("repos.{}.{field}", key_name(repo))
}

/// A set list never takes review away from an entry the file requires.
pub(super) fn file_entries(
    file: &Config,
    path: &[String],
    value: &toml::Value,
) -> Result<(), String> {
    if path[0] != "repos" || path[2] != "deep_paths" {
        return Ok(());
    }
    let entries = value
        .as_array()
        .ok_or("deep_paths must be a list of strings")?;
    if let Some(missing) = file.repos[&path[1]]
        .deep_paths
        .iter()
        .find(|entry| !entries.iter().any(|v| v.as_str() == Some(entry.as_str())))
    {
        return Err(format!(
            "deep_paths may not drop file entry {missing:?}: it is the chief's to change in the file"
        ));
    }
    Ok(())
}

/// Workflow lists as the same inline TOML tables a set command takes.
pub(super) fn workflows(repo: &crate::config::Repo) -> String {
    let names =
        |names: &[String]| toml::Value::Array(names.iter().cloned().map(Into::into).collect());
    let list = repo
        .alert_workflows
        .iter()
        .map(|workflow| {
            toml::Value::Table(
                [
                    ("workflow".to_string(), workflow.workflow.clone().into()),
                    ("events".to_string(), names(&workflow.events)),
                    ("jobs".to_string(), names(&workflow.jobs)),
                ]
                .into_iter()
                .collect(),
            )
        })
        .collect();
    super::written(&toml::Value::Array(list)).unwrap_or_default()
}

#[cfg(test)]
mod tests;
