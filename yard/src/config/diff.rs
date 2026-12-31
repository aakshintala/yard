//! What a new config file changes against the live one, as yard reads both
//! (`docs/design/settings.md`, "`yard config check --against`").
//!
//! Holds: The reading of the live file, the comparison of the two files' keys
//! and list entries, and its text.
//!
//! Edit it for: What `yard config check --against` compares or prints.

use std::path::Path;

use serde::Serialize;
use toml::{Table, Value};

use super::live::{changed_keys, key_name};
use super::{ConfigError, ROLES_DIR, inline, role_files};

/// The keys that can name an entry of a list of tables: an entry's naming key
/// is the first of these it holds as a string.
const NAMING_KEYS: [&str; 7] = [
    "name", "workflow", "job", "path", "paths", "pattern", "model",
];

/// One changed key. Values are TOML written inline from the parsed value.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Change {
    pub(crate) key: String,
    #[serde(flatten)]
    pub(crate) what: What,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub(crate) enum What {
    /// The whole value on each side: `None` where the file has no such key.
    Value {
        old: Option<String>,
        new: Option<String>,
    },
    /// A list of tables, entry by entry.
    Entries {
        old_set: bool,
        new_set: bool,
        added: Vec<String>,
        removed: Vec<String>,
        changed: Vec<Entry>,
        order_changed: bool,
        unchanged: usize,
    },
}

/// An entry that is in both lists and differs.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Entry {
    pub(crate) old: String,
    pub(crate) new: String,
}

/// The live file's keys, joined with the role files beside it as a load joins
/// them. Only TOML is read: the live file need not pass this build's checks.
pub(crate) fn read_live(path: &Path) -> Result<Table, ConfigError> {
    let read = |path: &Path| -> Result<Table, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        text.parse().map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source: Box::new(source),
        })
    };
    let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let base = path.parent().unwrap_or(Path::new(""));
    let text = super::repos_d::join(&text, path, &base.join(super::REPOS_DIR), None)?;
    let mut table: Table = text.parse().map_err(|source| ConfigError::Parse {
        path: path.to_path_buf(),
        source: Box::new(source),
    })?;
    let dir = base;
    let dir = dir.join(ROLES_DIR);
    let files = role_files(&dir).map_err(|source| ConfigError::Read { path: dir, source })?;
    for (name, file) in files {
        let role = read(&file)?;
        let roles = table
            .entry("roles")
            .or_insert_with(|| Value::Table(Table::new()));
        if let Value::Table(roles) = roles {
            roles.insert(name, Value::Table(role));
        }
    }
    Ok(table)
}

/// Each key that differs between the two readings, as a reload names them.
pub(crate) fn changes(old: &Table, new: &Table) -> Vec<Change> {
    changed_keys(old, new)
        .into_iter()
        .map(|key| {
            let what = what(lookup(old, &key), lookup(new, &key));
            Change { key, what }
        })
        .collect()
}

/// The value at `name`, a dotted key as [`changed_keys`] writes it.
fn lookup<'a>(table: &'a Table, name: &str) -> Option<&'a Value> {
    table.iter().find_map(|(key, value)| {
        let rest = name.strip_prefix(&key_name(key))?;
        match rest.strip_prefix('.') {
            Some(rest) => lookup(value.as_table()?, rest),
            None => rest.is_empty().then_some(value),
        }
    })
}

/// The entries of `value` when it is compared entry by entry: a list whose
/// every item is a table, or a key the file does not have.
fn tables(value: Option<&Value>) -> Option<Vec<&Value>> {
    match value {
        None => Some(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .all(Value::is_table)
            .then(|| items.iter().collect()),
        Some(_) => None,
    }
}

fn what(old: Option<&Value>, new: Option<&Value>) -> What {
    match (tables(old), tables(new)) {
        (Some(was), Some(is)) if !(was.is_empty() && is.is_empty()) => {
            entries(&was, &is, old.is_some(), new.is_some())
        }
        _ => What::Value {
            old: old.map(inline),
            new: new.map(inline),
        },
    }
}

fn naming(entry: &Value) -> Option<(&'static str, &str)> {
    NAMING_KEYS
        .iter()
        .find_map(|key| Some((*key, entry.get(key)?.as_str()?)))
}

fn entries(old: &[&Value], new: &[&Value], old_set: bool, new_set: bool) -> What {
    // For each old entry, the new one that is the same entry.
    let mut pair: Vec<Option<usize>> = vec![None; old.len()];
    let mut taken = vec![false; new.len()];
    // Equal entries first, first to first.
    for (was, slot) in old.iter().zip(&mut pair) {
        let found = (0..new.len()).find(|&j| !taken[j] && new[j] == *was);
        if let Some(j) = found {
            taken[j] = true;
            *slot = Some(j);
        }
    }
    let unchanged = pair.iter().flatten().count();
    // Then, of those left, a naming value that one old and one new entry hold.
    let left_old: Vec<usize> = (0..old.len()).filter(|&i| pair[i].is_none()).collect();
    let left_new: Vec<usize> = (0..new.len()).filter(|&j| !taken[j]).collect();
    for &i in &left_old {
        let Some(name) = naming(old[i]) else {
            continue;
        };
        let alone = left_old
            .iter()
            .filter(|&&other| naming(old[other]) == Some(name))
            .count()
            == 1;
        let mut same = left_new.iter().filter(|&&j| naming(new[j]) == Some(name));
        if let (true, Some(&j), None) = (alone, same.next(), same.next()) {
            taken[j] = true;
            pair[i] = Some(j);
        }
    }
    let changed = left_old
        .iter()
        .filter_map(|&i| {
            Some(Entry {
                old: inline(old[i]),
                new: inline(new[pair[i]?]),
            })
        })
        .collect();
    let removed = (0..old.len())
        .filter(|&i| pair[i].is_none())
        .map(|i| inline(old[i]))
        .collect();
    let added = (0..new.len())
        .filter(|&j| !taken[j])
        .map(|j| inline(new[j]))
        .collect();
    What::Entries {
        old_set,
        new_set,
        added,
        removed,
        changed,
        order_changed: !pair.iter().flatten().is_sorted(),
        unchanged,
    }
}

/// The changes as `yard config check` prints them: one block per key.
pub(crate) fn text(changes: &[Change]) -> String {
    if changes.is_empty() {
        return "no change".to_string();
    }
    let mut lines = Vec::new();
    for Change { key, what } in changes {
        lines.push(key.clone());
        match what {
            What::Value { old, new } => {
                let shown = |value: &Option<String>| value.clone().unwrap_or("(not set)".into());
                lines.push(format!("  old: {}", shown(old)));
                lines.push(format!("  new: {}", shown(new)));
            }
            What::Entries {
                old_set,
                new_set,
                added,
                removed,
                changed,
                order_changed,
                unchanged,
            } => {
                if !old_set {
                    lines.push("  old: (not set)".to_string());
                }
                if !new_set {
                    lines.push("  new: (not set)".to_string());
                }
                lines.extend(removed.iter().map(|entry| format!("  removed: {entry}")));
                lines.extend(
                    changed
                        .iter()
                        .map(|Entry { old, new }| format!("  changed: {old} -> {new}")),
                );
                lines.extend(added.iter().map(|entry| format!("  added: {entry}")));
                if *order_changed {
                    lines.push("  order changed".to_string());
                }
                match unchanged {
                    0 => {}
                    1 => lines.push("  1 unchanged entry not shown".to_string()),
                    n => lines.push(format!("  {n} unchanged entries not shown")),
                }
            }
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests;
