//! Operating settings (`docs/design/settings.md`): the keys `yard set`
//! takes, the bound on each, the pool a set model list names its models
//! from, and the config in force: the file with every set value applied.
//!
//! The file gives each default; a stored value replaces it at its next use.
//! A pass takes the config in force when it starts, so a running job keeps
//! what it started with and the next job takes the new value.
//!
//! Holds: the model pool and setting changes. Keys, effective settings and
//! views live in `settings/keys.rs`, `settings/force.rs` and `settings/view.rs`;
//! opening the store as the config says is in `settings/opening.rs`;
//! settings tests and their shared fixtures live under `settings/tests/`.
//!
//! Edit it for: model entries and changing operating settings.

#[cfg(test)]
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use serde_json::{Value, json};

use crate::config::{Config, Model, Step};
use crate::store::{SettingEvent, SettingRow, Store, StoreError};
use crate::types::Tier;

mod approval;
mod force;
mod keys;
mod limits;
pub mod opening;
mod repo;
mod view;

pub(crate) use approval::{decision_needed, set_decided};
use force::merged;
pub(crate) use force::{
    NewlyIgnored, at_start, at_start_with_ignored, file_limits, in_force, in_force_shared,
};
use keys::{CONSOLE, STEPS, console_key};
#[cfg(test)]
use keys::{GIB, KIB, MIB, REPO_KEYS};
pub(crate) use keys::{Key, LIST};
use view::shown;
pub(crate) use view::{operating, text, toml_text, view};

/// The longest `--why`, in bytes.
pub(crate) const WHY_MAX: usize = 200;

/// The models a set list may name, each with its whole entry: the file's
/// `[[models.pool]]`, then each other name the file's model lists give one
/// entry ([`entry_of`]), in the file's order.
pub(crate) fn pool(file: &Config) -> Vec<Model> {
    let steps = STEPS.iter().filter_map(|step| step_of(file, step));
    let roles = file
        .roles
        .iter()
        .flatten()
        .flat_map(|(_, role)| role.model_steps())
        .map(|(_, step)| step);
    let listed = steps
        .chain(roles)
        .flat_map(|step| Tier::ALL.map(|tier| step.get(tier).to_vec()))
        .flatten();
    let mut out: Vec<Model> = Vec::new();
    for entry in file.models.pool.iter().cloned().chain(listed) {
        if !out.iter().any(|had| had.model == entry.model)
            && let Ok(entry) = entry_of(file, &entry.model)
        {
            out.push(entry);
        }
    }
    out
}

/// One TOML value, as `yard set` takes it: `3`, `"x"`, `["a", "b"]`.
fn parse_value(text: &str) -> Result<toml::Value, String> {
    let table: toml::Table = toml::from_str(&format!("value = {text}"))
        .map_err(|_| format!("{text} is not one TOML value, such as 3, \"x\" or [\"a\", \"b\"]"))?;
    match (table.len(), table.get("value")) {
        (1, Some(value)) => Ok(value.clone()),
        _ => Err(format!("{text} is not one TOML value")),
    }
}

/// A supported TOML value, canonically written on one line; `None` for
/// values operating settings do not take.
fn written(value: &toml::Value) -> Option<String> {
    match value {
        toml::Value::Integer(n) => Some(n.to_string()),
        // A JSON string is a TOML basic string, but for DEL, which JSON
        // leaves raw and TOML does not take.
        toml::Value::String(text) => serde_json::to_string(text)
            .ok()
            .map(|text| text.replace('\u{7f}', "\\u007f")),
        toml::Value::Array(list) => {
            let items: Option<Vec<String>> = list.iter().map(written).collect();
            Some(format!("[{}]", items?.join(", ")))
        }
        toml::Value::Boolean(b) => Some(b.to_string()),
        toml::Value::Table(table) => {
            let items: Option<Vec<String>> = table
                .iter()
                .map(|(name, value)| {
                    Some(format!(
                        "{} = {}",
                        crate::config::live::key_name(name),
                        written(value)?
                    ))
                })
                .collect();
            Some(format!("{{ {} }}", items?.join(", ")))
        }
        _ => None,
    }
}

/// The file's entry for `model`: its `[[models.pool]]` row, else the one
/// entry every list of the file gives it. A name the file does not hold is
/// refused, and so is one whose entries differ with no pool row.
pub(crate) fn entry_of(file: &Config, model: &str) -> Result<Model, String> {
    if let Some(entry) = file.models.pool.iter().find(|entry| entry.model == model) {
        return Ok(entry.clone());
    }
    let steps = STEPS.iter().filter_map(|step| step_of(file, step));
    let roles = file
        .roles
        .iter()
        .flatten()
        .flat_map(|(_, role)| role.model_steps())
        .map(|(_, step)| step);
    let mut found: Vec<Model> = Vec::new();
    for step in steps.chain(roles) {
        for entry in Tier::ALL.iter().flat_map(|tier| step.get(*tier)) {
            // `equal` is of the entry's place on that list, not the model's.
            let entry = Model {
                equal: false,
                ..entry.clone()
            };
            if entry.model == model && !found.contains(&entry) {
                found.push(entry);
            }
        }
    }
    match &found[..] {
        [] => Err(format!(
            "model {model:?} is not in the file: neither [[models.pool]] nor any model list \
             names it; adding a model is an edit to the file"
        )),
        [entry] => Ok(entry.clone()),
        _ => Err(format!(
            "model {model:?} has differing entries in the file and no [[models.pool]] row: \
             add one to say which entry a set list takes"
        )),
    }
}

fn step_of<'a>(config: &'a Config, step: &str) -> Option<&'a Step> {
    let models = &config.models;
    Some(match step {
        "diagnose" => &models.diagnose,
        "build" => &models.build,
        "review" => &models.review,
        "behaviour" => &models.behaviour,
        "questions" => &models.questions,
        "fix" => &models.fix,
        "verify" => &models.verify,
        _ => return None,
    })
}

/// A model entry as the file writes it, without `equal`: a set list is in
/// strict order (`docs/design/settings.md`, "The pool").
fn entry_value(entry: &Model) -> toml::Value {
    let mut table = toml::Table::new();
    table.insert("model".into(), entry.model.clone().into());
    table.insert("family".into(), entry.family.clone().into());
    for (name, value) in [
        ("effort", &entry.effort),
        ("provider", &entry.provider),
        ("quota_key", &entry.quota_key),
        ("display", &entry.display),
        ("harness", &entry.harness),
    ] {
        if let Some(value) = value {
            table.insert(name.into(), value.clone().into());
        }
    }
    toml::Value::Table(table)
}

/// `yard set <key> <value>`, or `--clear` with `None`, by `by`: the value
/// held to its bound, then the file with every set value and this one
/// checked as a load checks it. A refusal writes nothing.
pub fn set(
    file: &Config,
    store: &Store,
    name: &str,
    text: Option<&str>,
    by: &str,
    why: &str,
) -> Result<SettingEvent, StoreError> {
    set_decided(file, store, name, text, (by, why), None)
}

/// Change one skill without losing the other selections, in the same transaction.
pub(crate) fn set_one_skill(
    file: &Config,
    store: &Store,
    name: &str,
    skill: &str,
    value: &str,
    by: &str,
) -> Result<SettingEvent, StoreError> {
    store.joined(|| {
        let key = Key::of(file, name).map_err(StoreError::SettingRefused)?;
        if !matches!(key.path.as_slice(), [table, _, field] if table == "roles" && field == "skills")
            && !matches!(key.path.as_slice(), [table, _, _, field] if table == "pipeline" && field == "skills")
        {
            return Err(StoreError::SettingRefused("target must be a role or pipeline skill selection".into()));
        }
        if skill.is_empty() || !matches!(value, "off" | "useful" | "always") {
            return Err(StoreError::SettingRefused("give a skill and off, useful or always".into()));
        }
        let current = in_force(file, store)?;
        let mut table = parse_value(&shown(&current, &key)).map_err(StoreError::SettingRefused)?
            .as_table().cloned().ok_or_else(|| StoreError::SettingRefused("invalid skill selection".into()))?;
        let mut retained = table.clone();
        retained.remove(skill);
        match value {
            "off" => { table.remove(skill); }
            _ => { table.insert(skill.to_owned(), toml::Value::String(value.to_owned())); }
        }
        let text = written(&toml::Value::Table(table)).ok_or_else(|| StoreError::SettingRefused("invalid skill selection".into()))?;
        approval::set_retaining(file, store, name, Some(&text), (by, "Skills selection"), None, Some(&retained))
    })
}

/// `yard set --dry-run` for a repo's key: every check [`set`] makes but
/// `--why` and decision approval, writing nothing. The two lines are the state now and
/// the state asked for, each written from the value as yard parsed it.
pub(crate) fn dry_run(
    file: &Config,
    store: &Store,
    name: &str,
    text: Option<&str>,
    by: &str,
) -> Result<(String, String), StoreError> {
    let refused = StoreError::SettingRefused;
    let (key, value) = asked(file, name, text, by, None).map_err(refused)?;
    let [table, named, field] = &key.path[..] else {
        return Err(refused(format!(
            "{name}: --dry-run is for the repos.<name>.* keys"
        )));
    };
    if table != "repos" {
        return Err(refused(format!(
            "{name}: --dry-run is for the repos.<name>.* keys"
        )));
    }
    store.try_setting(name, value.as_deref(), by, file.chief(), |rows| {
        loads(file, name, rows)
    })?;
    let line = repo::toml_name(named, field);
    let old = shown(&in_force(file, store)?, &key);
    let old = match old.as_str() {
        "unset" => format!("{line} is unset"),
        old => format!("{line} = {old}"),
    };
    let new = match value {
        Some(value) => format!("{line} = {value}"),
        None => format!("clear {line}"),
    };
    Ok((old, new))
}

/// The key `by` asks to set and the value as it is stored: `None` to clear.
fn asked(
    file: &Config,
    name: &str,
    text: Option<&str>,
    by: &str,
    retained: Option<&toml::Table>,
) -> Result<(Key, Option<String>), String> {
    let key = Key::of(file, name)?;
    if let ("repos", Some(named)) = (key.path[0].as_str(), key.path.get(1)) {
        repo::owned(file, name, named, by)?;
    }
    if let [table, role, field] = &key.path[..]
        && table == "roles"
        && field == "skills"
        && !crate::store::holds_settings(by)
        && file.chief() != Some(by)
        && role != by
    {
        return Err(format!(
            "{name}: {by} may only change their own role's skills"
        ));
    }
    if let [table, pipeline, _, field] = &key.path[..]
        && table == "pipeline"
        && field == "skills"
        && !crate::store::holds_settings(by)
        && file.chief() != Some(by)
    {
        use crate::values::ticket::TicketKind;
        let mut used = false;
        for (repo, settings) in &file.repos {
            let uses = [TicketKind::Task, TicketKind::Bug, TicketKind::Sweep]
                .into_iter()
                .any(|kind| {
                    settings
                        .pipeline
                        .as_ref()
                        .map_or("default", |choice| choice.name(kind))
                        == pipeline
                });
            used |= uses;
            if uses && file.repo_role(repo) != Some(by) {
                return Err(format!(
                    "{name}: {by} does not own {repo}, which uses {pipeline}"
                ));
            }
        }
        if !used {
            return Err(format!(
                "{name}: no repo uses {pipeline}, so only the chief, owner or admin may change it"
            ));
        }
    }
    // Stored as TOML writes it, so `from` and `to` read alike.
    let value = match text {
        Some(text) => {
            let held = key.value(file, text)?;
            if key.path.last().is_some_and(|field| field == "skills") {
                let pack = crate::skills::Pack::of(file)
                    .ok_or_else(|| format!("{name}: no skills pack configured"))?;
                let index = pack
                    .state()
                    .index
                    .ok_or_else(|| format!("{name}: skills pack has not been read"))?;
                for (skill, value) in held.as_table().into_iter().flatten() {
                    if index.skill(skill).is_none()
                        && retained.and_then(|table| table.get(skill)) != Some(value)
                    {
                        return Err(format!("{name}: no skill named {skill} in the pack"));
                    }
                }
            }
            limits::one_way(file, name, &held, by)?;
            let value = parse_value(text)?;
            Some(written(&value).unwrap_or_else(|| text.trim().to_string()))
        }
        None => None,
    };
    Ok((key, value))
}

/// The file with the rows as they would be after `name` changes, loaded.
fn loads(file: &Config, name: &str, rows: &[SettingRow]) -> Result<(), String> {
    let used: Vec<&SettingRow> = rows.iter().filter(|row| row.ignored.is_none()).collect();
    merged(file, &used)
        .map(|_| ())
        .map_err(|(key, why)| match key {
            Some(key) if key != name => format!("the set value of {key}: {why}"),
            _ => format!("the config with this value does not load: {why}"),
        })
}

/// The set values that still win over keys of the file that `changed`
/// (dotted names, as [`crate::config::live::changed_keys`] gives them):
/// each key and who set it.
pub(crate) fn shadowed(
    file: &Config,
    store: &Store,
    changed: &[String],
) -> Result<Vec<(String, String)>, StoreError> {
    let under = |long: &str, short: &str| {
        long.strip_prefix(short)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    Ok(store
        .settings()?
        .into_iter()
        .filter(|row| row.ignored.is_none())
        .filter(|row| {
            let Ok(key) = Key::of(file, &row.key) else {
                return false;
            };
            let mut path: Vec<String> = key
                .path
                .iter()
                .enumerate()
                .flat_map(|(index, part)| {
                    if key.path[0] == "repos" && index == 2 {
                        part.split('.').collect::<Vec<_>>()
                    } else {
                        vec![part.as_str()]
                    }
                })
                .map(crate::config::live::key_name)
                .collect();
            path.extend(key.tier.map(|tier| tier.to_string()));
            let path = path.join(".");
            changed
                .iter()
                .any(|changed| under(changed, &path) || under(&path, changed))
        })
        .map(|row| (row.key, row.by))
        .collect())
}

#[cfg(test)]
mod tests;
