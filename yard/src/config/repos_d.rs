//! Loading the existing settings of repos from files beside the config.
//! Edit for the file names, joining rules and errors in repo-policy.md section 2.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use super::{ConfigError, inline, live::key_name, role_files};

/// The directory of the repo files, beside the config file.
pub(crate) const REPOS_DIR: &str = "repos.d";

/// A repo file not in place yet: the config is read as if `staged` were
/// already at `target`.
pub(crate) struct Candidate<'a> {
    pub(crate) target: &'a Path,
    pub(crate) staged: &'a Path,
}

/// Join the repo files to the config's TOML, without applying repo defaults.
/// With a `candidate`, its staged text is read in place of its target's, and
/// an error in it names the target.
pub(super) fn join(
    text: &str,
    path: &Path,
    dir: &Path,
    candidate: Option<&Candidate<'_>>,
) -> Result<String, ConfigError> {
    let mut files = role_files(dir).map_err(|source| ConfigError::Read {
        path: dir.to_path_buf(),
        source,
    })?;
    if let Some(Candidate { target, .. }) = candidate
        && let Some(stem) = target.file_stem()
    {
        files.insert(stem.to_string_lossy().into_owned(), target.to_path_buf());
    }
    if files.is_empty() {
        return Ok(text.to_string());
    }
    // Leave errors in the main file to the regular parser, with its line number.
    let Ok(mut table) = text.parse::<toml::Table>() else {
        return Ok(text.to_string());
    };
    for (stem, file) in files {
        let read = match candidate {
            Some(candidate) if candidate.target == file => candidate.staged,
            _ => &file,
        };
        let body = std::fs::read_to_string(read).map_err(|source| ConfigError::Read {
            path: file.clone(),
            source,
        })?;
        let mut repo: toml::Table = body.parse().map_err(|source| ConfigError::Parse {
            path: file.clone(),
            source: Box::new(source),
        })?;
        let name = match repo.remove("repo") {
            Some(toml::Value::String(name)) => name,
            _ => {
                return Err(ConfigError::Repos {
                    path: file,
                    message: "repo must name the repository as owner/name".into(),
                });
            }
        };
        let parts: Vec<_> = name.split('/').collect();
        if parts.len() != 2
            || parts.iter().any(|part| part.is_empty())
            || stem != format!("{}--{}", parts[0], parts[1])
        {
            return Err(ConfigError::Repos {
                path: file,
                message: format!("repo {name:?} does not match the file name <owner>--<name>.toml"),
            });
        }
        let repos = table
            .entry("repos")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let Some(repos) = repos.as_table_mut() else {
            return Err(ConfigError::Repos {
                path: path.to_path_buf(),
                message: "repos is not a table".into(),
            });
        };
        let target = repos
            .entry(name.clone())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let Some(target) = target.as_table_mut() else {
            return Err(ConfigError::Repos {
                path: path.to_path_buf(),
                message: format!("repo {name:?} is not a table"),
            });
        };
        for (key, value) in repo {
            if target.contains_key(&key) {
                return Err(ConfigError::Repos {
                    path: file.clone(),
                    message: format!(
                        "repo {name:?} key {key:?} is set in both {} and {}",
                        path.display(),
                        file.display()
                    ),
                });
            }
            target.insert(key, value);
        }
    }
    // TOML values can be rendered inline. Preserve the two tables whose
    // source order is meaningful to the scheduler and role routing.
    let pipeline_order = pipeline_order(text);
    let mut out = String::new();
    for (key, value) in &table {
        let rendered = if (key == "hosts" || key == "roles")
            && let Some(values) = value.as_table()
        {
            let mut order = super::load::table_order(text, key).unwrap_or_default();
            for name in values.keys() {
                if !order.contains(name) {
                    order.push(name.clone());
                }
            }
            let entries: Vec<_> = order
                .iter()
                .filter_map(|name| {
                    values
                        .get(name)
                        .map(|value| format!("{} = {}", key_name(name), inline(value)))
                })
                .collect();
            format!("{{ {} }}", entries.join(", "))
        } else if key == "pipeline" {
            ordered_pipelines(value, &pipeline_order)
        } else {
            inline(value)
        };
        out.push_str(&format!("{} = {}\n", key_name(key), rendered));
    }
    Ok(out)
}

/// Pipeline nodes, like hosts and roles, have meaningful source order.
fn pipeline_order(text: &str) -> BTreeMap<String, Vec<String>> {
    #[derive(Deserialize)]
    struct Tables {
        #[serde(default)]
        pipeline: BTreeMap<String, BTreeMap<toml::Spanned<String>, serde::de::IgnoredAny>>,
    }
    let Ok(tables) = toml::from_str::<Tables>(text) else {
        return BTreeMap::new();
    };
    tables
        .pipeline
        .into_iter()
        .map(|(name, nodes)| {
            let mut nodes: Vec<_> = nodes.into_keys().collect();
            nodes.sort_by_key(|key| key.span().start);
            (
                name,
                nodes.into_iter().map(toml::Spanned::into_inner).collect(),
            )
        })
        .collect()
}

fn ordered_pipelines(value: &toml::Value, order: &BTreeMap<String, Vec<String>>) -> String {
    let Some(pipelines) = value.as_table() else {
        return inline(value);
    };
    let entries: Vec<_> = pipelines
        .iter()
        .map(|(name, nodes)| {
            let Some(nodes) = nodes.as_table() else {
                return format!("{} = {}", key_name(name), inline(nodes));
            };
            let mut names = order.get(name).cloned().unwrap_or_default();
            for key in nodes.keys() {
                if !names.contains(key) {
                    names.push(key.clone());
                }
            }
            let entries: Vec<_> = names
                .iter()
                .filter_map(|key| {
                    nodes
                        .get(key)
                        .map(|value| format!("{} = {}", key_name(key), inline(value)))
                })
                .collect();
            format!("{} = {{ {} }}", key_name(name), entries.join(", "))
        })
        .collect();
    format!("{{ {} }}", entries.join(", "))
}
