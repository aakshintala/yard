//! The check made before every Antigravity role start and resume: nothing of
//! the person's would load (`yard/docs/design/harness.md`, "Antigravity").
//!
//! Holds: the names refused in the job account's home and in the workspace,
//! and the exact content allowed of each file `agy` writes itself. It reads
//! only those files, never the login.

use serde_json::Value;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

/// Paths under the home that stop a start when they exist.
const REFUSED: [&str; 6] = [
    ".gemini/AGENTS.md",
    ".gemini/GEMINI.md",
    ".gemini/skills",
    ".gemini/antigravity-cli/settings.json",
    ".gemini/antigravity-cli/skills",
    ".gemini/antigravity-cli/plugins",
];
const AGENT_SKILLS: &str = ".agents/skills";

/// Names that stop a start in the workspace or a parent up to the
/// repository root.
const WORKSPACE: [&str; 7] = [
    "AGENTS.md",
    "GEMINI.md",
    ".agents",
    ".agent",
    "_agents",
    "_agent",
    ".gemini/config.json",
];

/// Nothing of the person's loads from `home` or above `workspace`, or why a
/// start is refused: the path, and what to do.
pub(crate) fn check(home: &Path, workspace: &Path) -> Result<(), String> {
    for name in REFUSED.into_iter().chain([AGENT_SKILLS]) {
        absent_or_empty(&home.join(name))?;
    }
    config_dir(&home.join(".gemini/config"))?;
    for dir in workspace.ancestors() {
        for name in WORKSPACE {
            let path = dir.join(name);
            if found(&path)?.is_some() {
                return Err(refusal(&path));
            }
        }
        if found(&dir.join(".git"))?.is_some() {
            break;
        }
    }
    Ok(())
}

fn refusal(path: &Path) -> String {
    format!(
        "Antigravity would load {} into a role's session: move it, or give the role its own account",
        path.display()
    )
}

/// The path's own metadata, `None` when nothing is there.
fn found(path: &Path) -> Result<Option<fs::Metadata>, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound) => Ok(None),
        Err(_) => Err(refusal(path)),
    }
}

/// The names in a real folder; anything else is refused.
fn entries(path: &Path) -> Result<Vec<fs::DirEntry>, String> {
    fs::read_dir(path)
        .and_then(Iterator::collect)
        .map_err(|_| refusal(path))
}

fn absent_or_empty(path: &Path) -> Result<(), String> {
    match found(path)? {
        None => Ok(()),
        Some(meta) if meta.is_dir() && entries(path)?.is_empty() => Ok(()),
        Some(_) => Err(refusal(path)),
    }
}

/// `~/.gemini/config`: only what `agy` writes there itself, by content.
fn config_dir(dir: &Path) -> Result<(), String> {
    match found(dir)? {
        None => return Ok(()),
        Some(meta) if meta.is_dir() => {}
        Some(_) => return Err(refusal(dir)),
    }
    for entry in entries(dir)? {
        let path = entry.path();
        let kind = entry.file_type().map_err(|_| refusal(&path))?;
        match entry.file_name().to_str() {
            Some("mcp_config.json") if kind.is_file() => {
                let text = read(&path)?;
                if !text.is_empty() && !no_server(&text) {
                    return Err(refusal(&path));
                }
            }
            Some(".migrated") if kind.is_file() && read(&path)?.is_empty() => {}
            Some("plugins") if kind.is_dir() => absent_or_empty(&path)?,
            Some("projects") if kind.is_dir() => projects(&path)?,
            Some("config.json") if kind.is_file() => {
                if !only_swarm(&read(&path)?) {
                    return Err(refusal(&path));
                }
            }
            _ => return Err(refusal(&path)),
        }
    }
    Ok(())
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|_| refusal(path))
}

/// `value` is an object with no key outside `keys`.
fn only_keys<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a serde_json::Map<String, Value>> {
    value
        .as_object()
        .filter(|o| o.keys().all(|k| keys.contains(&k.as_str())))
}

fn no_server(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|v| {
        only_keys(&v, &["mcpServers"]).is_some_and(|o| {
            o.get("mcpServers")
                .is_none_or(|s| s.as_object().is_some_and(|s| s.is_empty()))
        })
    })
}

fn only_swarm(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|v| {
        only_keys(&v, &["plugins"]).is_some_and(|o| {
            o.get("plugins").is_none_or(|p| {
                only_keys(p, &["swarm"]).is_some_and(|p| {
                    p.get("swarm").is_none_or(|s| {
                        only_keys(s, &["enabled"])
                            .is_some_and(|s| s.values().all(Value::is_boolean))
                    })
                })
            })
        })
    })
}

/// One `projects/*.json` as the trial saw it: an id, a name and resources
/// that are plain folders.
fn plain_project(text: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let Some(project) = only_keys(&v, &["id", "name", "projectResources"]) else {
        return false;
    };
    if !["id", "name"]
        .iter()
        .all(|k| project.get(*k).is_none_or(Value::is_string))
    {
        return false;
    }
    let Some(resources) = project.get("projectResources") else {
        return true;
    };
    let Some(resources) = only_keys(resources, &["resources"]) else {
        return false;
    };
    resources.get("resources").is_none_or(|list| {
        list.as_array().is_some_and(|list| {
            list.iter().all(|one| {
                only_keys(one, &["folderUri"]).is_some_and(|o| {
                    o.get("folderUri")
                        .and_then(Value::as_str)
                        .is_some_and(|uri| uri.starts_with("file://"))
                })
            })
        })
    })
}

fn projects(dir: &Path) -> Result<(), String> {
    for entry in entries(dir)? {
        let path = entry.path();
        let file = entry.file_type().is_ok_and(|t| t.is_file())
            && path.extension().is_some_and(|e| e == "json");
        if !file || !plain_project(&read(&path)?) {
            return Err(refusal(&path));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
