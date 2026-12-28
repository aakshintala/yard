//! Operating settings (`docs/design/settings.md`): the keys `yard set`
//! takes, the bound on each, the pool a set model list names its models
//! from, and the config in force: the file with every set value applied.
//!
//! The file gives each default; a stored value replaces it at its next use.
//! A pass takes the config in force when it starts, so a running job keeps
//! what it started with and the next job takes the new value.
//!
//! Holds: the model pool, settings in force, setting changes and their view.
//! Keys and their bounds live in `settings/keys.rs`; settings tests and their
//! shared fixtures live under `settings/tests/`.
//!
//! Edit it for: applying, changing or displaying operating settings.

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
mod keys;
mod limits;
mod repo;

pub(crate) use approval::{decision_needed, set_decided};
use keys::{CONSOLE, STEPS, console_key};
#[cfg(test)]
use keys::{GIB, KIB, MIB, REPO_KEYS};
pub(crate) use keys::{Key, LIST};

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

/// A key's path in the file and the value put there.
type Set = (Vec<String>, toml::Value);

/// What `rows` put in the file: each key's path and value, in key order, a
/// tier's list as its whole step. Refused with the key and why for a key or
/// value the file does not allow.
fn sets_of(file: &Config, rows: &[&SettingRow]) -> Result<Vec<Set>, (String, String)> {
    let mut rows = rows.to_vec();
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    // The file as the sets so far leave it, for a tier set inside a step.
    let mut working: toml::Table = toml::from_str(&file.file.0).unwrap_or_default();
    let mut sets = Vec::new();
    for row in rows {
        let refused = |why: String| (row.key.clone(), why);
        let key = Key::of(file, &row.key).map_err(refused)?;
        let mut value = key.value(file, &row.value).map_err(refused)?;
        // A role's value past a file value lowered since is not used.
        limits::one_way(file, &row.key, &value, &row.by).map_err(refused)?;
        if let Some(tier) = key.tier {
            let step = working
                .get("models")
                .and_then(|models| models.get(&key.path[1]))
                .cloned();
            let mut tiers = match step {
                Some(toml::Value::Table(table)) if !table.contains_key("model") => table,
                Some(list) => Tier::ALL
                    .iter()
                    .map(|tier| (tier.to_string(), list.clone()))
                    .collect(),
                None => toml::Table::new(),
            };
            tiers.insert(tier.to_string(), value);
            value = toml::Value::Table(tiers);
        }
        if let Some(toml::Value::Table(models)) = working.get_mut(&key.path[0])
            && key.path.len() == 2
        {
            models.insert(key.path[1].clone(), value.clone());
        }
        let mut path = key.path;
        if path[0] == "repos"
            && let Some(field) = path.pop()
        {
            path.extend(field.split('.').map(str::to_string));
        }
        sets.push((path, value));
    }
    Ok(sets)
}

/// The file with `rows` applied, checked whole as a load checks it.
fn merged(file: &Config, rows: &[&SettingRow]) -> Result<Config, (Option<String>, String)> {
    let sets = sets_of(file, rows).map_err(|(key, why)| (Some(key), why))?;
    let mut config = Config::parse_with(&file.file.0, &file.file.1, &sets)
        .map_err(|error| (None, error.to_string().trim().to_string()))?;
    config.source = file.source.clone();
    // Found in roles.d at load; a reparse of the merged text cannot see where.
    config.role_files = file.role_files.clone();
    // Read from the template files at load; a reparse cannot see them.
    config.templates = file.templates.clone();
    // The most `files/` holds is at least the largest file (D-324-1).
    let sizes = ["console.file_max_bytes", "console.files_max_total_bytes"];
    if rows.iter().any(|row| sizes.contains(&row.key.as_str()))
        && let Some(console) = &config.console
        && console.files_max_total_bytes < console.file_max_bytes
    {
        return Err((
            None,
            format!(
                "console.files_max_total_bytes is {}, below console.file_max_bytes ({}): \
                 the most files may hold is at least the largest file",
                console.files_max_total_bytes, console.file_max_bytes
            ),
        ));
    }
    Ok(config)
}

/// A merged config and what it was built from: the file and the stored rows.
type Built = (Arc<Config>, Vec<SettingRow>, Arc<Config>);

/// The merged configs built in this process, by database, newest last, for
/// every store to share (settings.md). More than one is kept for a database
/// so a pass still on the file from before a reload does not rebuild at
/// each turn with the dispatcher.
static BUILT: LazyLock<Mutex<HashMap<PathBuf, Vec<Built>>>> = LazyLock::new(Mutex::default);

/// How many merged configs are kept for one database.
const KEPT: usize = 4;

/// [`merged`] over the rows in use, built once for a given `file` and `rows`.
/// A merge that fails is not kept.
fn built(file: &Arc<Config>, rows: Vec<SettingRow>) -> Result<Arc<Config>, String> {
    // Held over the build, so two stores asking at once share one.
    let mut all = BUILT.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = all.entry(file.database.clone()).or_default();
    if let Some((.., config)) = kept
        .iter()
        .find(|(was, read, _)| *read == rows && (Arc::ptr_eq(was, file) || **was == **file))
    {
        return Ok(config.clone());
    }
    let used: Vec<&SettingRow> = rows.iter().filter(|row| row.ignored.is_none()).collect();
    crate::dispatcher::counts::config_built();
    let config = Arc::new(merged(file, &used).map_err(|(_, why)| why)?);
    if kept.len() == KEPT {
        kept.remove(0);
    }
    kept.push((file.clone(), rows, config.clone()));
    Ok(config)
}

/// The config in force: `file` with every stored value start did not
/// ignore. A read of the stored values that fails keeps the config of the
/// last read that succeeded and says so on stderr; with none yet, the error
/// goes to the caller. A stored value that no longer applies (which a set's
/// check and start keep from happening) is logged and the last good config,
/// or the file's, is used.
#[inline(never)]
pub(crate) fn in_force(file: &Config, store: &Store) -> Result<Config, StoreError> {
    let file = Arc::new(file.clone());
    read_in_force(&file, store, || file.clone()).map(Arc::unwrap_or_clone)
}

/// [`in_force`] with no copy of the config, for a caller that only reads it.
pub(crate) fn in_force_shared(
    file: &Arc<Config>,
    store: &Store,
) -> Result<Arc<Config>, StoreError> {
    read_in_force(file, store, || file.clone())
}

/// `own` is `file` as the caller shares it, used when no value applies.
fn read_in_force(
    file: &Arc<Config>,
    store: &Store,
    own: impl Fn() -> Arc<Config>,
) -> Result<Arc<Config>, StoreError> {
    let rows = match store.settings() {
        Ok(rows) => rows,
        Err(error) => {
            return match store.last_settings.borrow().clone() {
                Some(last) => {
                    eprintln!(
                        "yardd: reading the set values: {error}; the last read's are in force"
                    );
                    Ok(last)
                }
                None => Err(error),
            };
        }
    };
    let config = match rows.iter().all(|row| row.ignored.is_some()) {
        true => own(),
        false => built(file, rows).unwrap_or_else(|why| {
            eprintln!("yardd: the set values do not apply: {why}; the file's are in force");
            own()
        }),
    };
    *store.last_settings.borrow_mut() = Some(config.clone());
    Ok(config)
}

/// The limits on a file a post carries, as the config in force sets them;
/// the file's when the stored values cannot be read.
pub(crate) fn file_limits(file: &Config, store: &Store) -> crate::store::FileLimits {
    match in_force(file, store) {
        Ok(config) => config.file_limits(),
        Err(error) => {
            eprintln!("yardd: reading the set values for a file's limits: {error}");
            file.file_limits()
        }
    }
}

/// At start: check each stored value alone against the file, then those
/// left table by table, in key order, with the tables taken so far. A value
/// that fails is not used: it is marked ignored with the reason and
/// `setting.ignored` is appended once. A value that passes is used again.
/// Returns the config in force. The file alone was checked by its load.
/// A set value newly ignored while applying a file.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct NewlyIgnored {
    pub(crate) key: String,
    pub(crate) reason: String,
}

/// Apply the file, returning newly ignored values and telling the chief once.
pub(crate) fn at_start_with_ignored(
    file: &Config,
    store: &Store,
) -> Result<(Config, Vec<NewlyIgnored>), StoreError> {
    let before = store.settings()?;
    let config = at_start_inner(file, store)?;
    let ignored: Vec<NewlyIgnored> = store
        .settings()?
        .into_iter()
        .filter_map(|row| {
            let was_used = before
                .iter()
                .any(|old| old.key == row.key && old.ignored.is_none());
            row.ignored.filter(|_| was_used).map(|reason| NewlyIgnored {
                key: row.key,
                reason,
            })
        })
        .collect();
    if !ignored.is_empty() {
        use crate::store::{NewPost, OWNER, PostKind};
        let lines = ignored
            .iter()
            .map(|item| format!("{}: {}", item.key, item.reason))
            .collect::<Vec<_>>()
            .join("\n");
        if let Err(error) = store.new_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some(file.chief().unwrap_or(OWNER).to_string()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: format!("Set values are no longer in force\n\n{lines}"),
        }) {
            eprintln!("yardd: could not alert about ignored set values: {error}");
        }
    }
    Ok((config, ignored))
}

pub(crate) fn at_start(file: &Config, store: &Store) -> Result<Config, StoreError> {
    at_start_with_ignored(file, store).map(|(config, _)| config)
}

fn at_start_inner(file: &Config, store: &Store) -> Result<Config, StoreError> {
    let rows = store.settings()?;
    let mut left: Vec<&SettingRow> = Vec::new();
    for row in &rows {
        // Only the bound and the pool here; the family and load checks
        // need the other values and come once, whole, below.
        match sets_of(file, &[row]) {
            Ok(_) => left.push(row),
            Err((_, why)) => ignore(store, &row.key, &why)?,
        }
    }
    if merged(file, &left).is_ok() {
        for row in &left {
            if row.ignored.is_some() {
                store.use_setting(&row.key)?;
            }
        }
        return Ok(match left.is_empty() {
            true => file.clone(),
            false => merged(file, &left).unwrap_or_else(|_| file.clone()),
        });
    }
    let mut used: Vec<&SettingRow> = Vec::new();
    let mut tables: Vec<&str> = left.iter().map(|row| table_of(&row.key)).collect();
    tables.dedup();
    for table in tables {
        let group: Vec<&SettingRow> = left
            .iter()
            .copied()
            .filter(|row| table_of(&row.key) == table)
            .collect();
        let tried: Vec<&SettingRow> = used.iter().chain(&group).copied().collect();
        match merged(file, &tried) {
            Ok(_) => used = tried,
            Err((_, why)) => {
                for row in group {
                    ignore(
                        store,
                        &row.key,
                        &format!("with the other [{table}] values: {why}"),
                    )?;
                }
            }
        }
    }
    for row in &used {
        if row.ignored.is_some() {
            store.use_setting(&row.key)?;
        }
    }
    Ok(match used.is_empty() {
        true => file.clone(),
        false => merged(file, &used).unwrap_or_else(|_| file.clone()),
    })
}

fn ignore(store: &Store, key: &str, why: &str) -> Result<(), StoreError> {
    if store.ignore_setting(key, why)? {
        eprintln!("yardd: the set value of {key} is ignored, the file's is in force: {why}");
    }
    Ok(())
}

fn table_of(key: &str) -> &str {
    key.split('.').next().unwrap_or(key)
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
    let (key, value) = asked(file, name, text, by).map_err(refused)?;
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
) -> Result<(Key, Option<String>), String> {
    let key = Key::of(file, name)?;
    if let ("repos", Some(named)) = (key.path[0].as_str(), key.path.get(1)) {
        repo::owned(file, name, named, by)?;
    }
    // Stored as TOML writes it, so `from` and `to` read alike.
    let value = match text {
        Some(text) => {
            let held = key.value(file, text)?;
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

/// `yard settings`: each operating key with the value in force, the file's,
/// and who set it, when and why, or why it is ignored.
pub(crate) fn view(file: &Config, store: &Store) -> Result<Vec<Value>, StoreError> {
    let rows = store.settings()?;
    let config = in_force(file, store)?;
    let mut keys = Key::all(file);
    for row in &rows {
        if !keys.iter().any(|key| key.name == row.key)
            && let Ok(key) = Key::of(file, &row.key)
        {
            keys.push(key);
        }
    }
    // A stored value whose key the file no longer has: listed with why it
    // is not used.
    let gone = rows.iter().filter(|row| {
        !keys.iter().any(|key| key.name == row.key) && Key::of(file, &row.key).is_err()
    });
    let gone: Vec<Value> = gone
        .map(|row| {
            json!({
                "key": row.key,
                "value": "",
                "file": "",
                "set": {
                    "value": row.value,
                    "by": row.by,
                    "at": row.at.0,
                    "why": row.why,
                    "ignored": row.ignored.clone().unwrap_or_else(|| {
                        "the file no longer has this key".to_string()
                    }),
                },
            })
        })
        .collect();
    let mut listed: Vec<Value> = keys
        .iter()
        .map(|key| {
            let row = rows.iter().find(|row| row.key == key.name);
            json!({
                "key": key.name,
                "value": shown(&config, key),
                "file": shown(file, key),
                "set": row.map(|row| json!({
                    "value": row.value,
                    "by": row.by,
                    "at": row.at.0,
                    "why": row.why,
                    "ignored": row.ignored,
                })),
            })
        })
        .collect();
    listed.extend(gone);
    let events = store.setting_events()?;
    for row in &mut listed {
        if row["set"].is_object() {
            let decision = events
                .iter()
                .rev()
                .find(|event| event.name == "setting.changed" && event.payload["key"] == row["key"])
                .map(|event| event.payload["decision"].clone())
                .unwrap_or(Value::Null);
            row["set"]["decision"] = decision;
        }
    }
    Ok(listed)
}

/// The operating settings as `GET /api/settings` gives them
/// (console-api.md, Amendment 13): `{key, value, default, bound, set_by,
/// why, at, ignored}` for each key `yard settings` lists. `value` is the
/// value in force and `default` the file's, each as JSON (a number, a
/// name, a list), or the text `yard settings` shows when it is not one
/// TOML value; `set_by`, `why` and `at` are null for the file's value;
/// `ignored` says why a stored value is not in force.
pub(crate) fn operating(file: &Config, store: &Store) -> Result<Vec<Value>, StoreError> {
    let as_json = |text: &str| match parse_value(text) {
        Ok(value) => serde_json::to_value(value).unwrap_or_else(|_| json!(text)),
        Err(_) => json!(text),
    };
    let mut rows = view(file, store)?;
    let config = in_force(file, store)?;
    // No [console] table: the file settings are not set, but the console
    // still shows them with their built-in defaults (D-583-1).
    if file.console.is_none() {
        for key in CONSOLE.iter().filter_map(|(name, _)| console_key(name)) {
            let value = shown(file, &key);
            match rows.iter_mut().find(|row| row["key"] == key.name) {
                // A value stored while the table was there keeps its
                // "ignored" note.
                Some(row) => {
                    row["value"] = json!(value);
                    row["file"] = json!(value);
                }
                None => rows.push(json!({"key": key.name, "value": value, "file": value})),
            }
        }
    }
    Ok(rows
        .iter()
        .map(|row| {
            let key = row["key"].as_str().unwrap_or_default();
            let set = &row["set"];
            json!({
                "key": key,
                "value": as_json(row["value"].as_str().unwrap_or_default()),
                "default": as_json(row["file"].as_str().unwrap_or_default()),
                "bound": Key::of(file, key)
                    .ok()
                    .or_else(|| console_key(key))
                    .map(|key| key.bound()),
                "input": Key::of(file, key)
                    .ok()
                    .or_else(|| console_key(key))
                    .map(|key| key.input(file, &config)),
                "set_by": set["by"],
                "decision": set["decision"],
                "why": set["why"],
                "at": set["at"],
                "ignored": set["ignored"],
            })
        })
        .collect())
}

/// A value the console sends as JSON (a whole number, a name, or a list of
/// them), as the TOML text `yard set` takes; `None` for anything else.
pub(crate) fn toml_text(value: &Value) -> Option<String> {
    match value {
        Value::Number(n) => n.as_i64().map(|n| n.to_string()),
        Value::String(text) => serde_json::to_string(text).ok(),
        Value::Array(list) => {
            let items: Option<Vec<String>> = list.iter().map(toml_text).collect();
            Some(format!("[{}]", items?.join(", ")))
        }
        _ => None,
    }
}

/// A subject template as TOML text.
fn template(subject: &crate::subjects::Subject) -> String {
    written(&toml::Value::String(subject.to_string())).unwrap_or_default()
}

/// `key`'s value in `config`, as TOML text: a model list by its names.
fn shown(config: &Config, key: &Key) -> String {
    let names = |list: &[Model]| {
        let list = list
            .iter()
            .map(|entry| entry.model.clone().into())
            .collect();
        written(&toml::Value::Array(list)).unwrap_or_default()
    };
    let step = |step: &Step| match key.tier {
        Some(tier) => names(step.get(tier)),
        None if Tier::ALL
            .iter()
            .all(|tier| names(step.get(*tier)) == names(step.get(Tier::Small))) =>
        {
            names(step.get(Tier::Small))
        }
        None => Tier::ALL
            .iter()
            .map(|tier| format!("{tier} = {}", names(step.get(*tier))))
            .collect::<Vec<_>>()
            .join(", "),
    };
    let path: Vec<&str> = key.path.iter().map(String::as_str).collect();
    match path[..] {
        ["models", name] => step_of(config, name).map(step).unwrap_or_default(),
        ["roles", role, "model"] => config
            .role(role)
            .model
            .as_ref()
            .map_or_else(|| "none".to_string(), step),
        ["repos", repo, field] => config
            .repos
            .get(repo)
            .map(|repo| match field {
                "pull_requests.labels" => written(&toml::Value::Array(
                    repo.pull_requests
                        .labels
                        .iter()
                        .cloned()
                        .map(Into::into)
                        .collect(),
                ))
                .unwrap_or_default(),
                "pull_requests.draft" => repo.pull_requests.draft.to_string(),
                "pull_requests.draft_checks" => written(&toml::Value::Array(
                    repo.pull_requests
                        .draft_checks
                        .iter()
                        .cloned()
                        .map(Into::into)
                        .collect(),
                ))
                .unwrap_or_default(),
                "deep_paths" => written(&toml::Value::Array(
                    repo.deep_paths.iter().cloned().map(Into::into).collect(),
                ))
                .unwrap_or_default(),
                "open_pr_limit" => repo
                    .open_pr_limit
                    .map(|n| n.to_string())
                    .unwrap_or_default(),
                "split_lines" => repo.split_lines.to_string(),
                "merge_method" => written(&toml::Value::String(
                    match repo.merge_method {
                        crate::ports::github::MergeMethod::Squash => "squash",
                        crate::ports::github::MergeMethod::Merge => "merge",
                    }
                    .into(),
                ))
                .unwrap_or_default(),
                "close_issue" => serde_json::to_string(&repo.close_issue).unwrap_or_default(),
                "file_flake_tickets" => repo.file_flake_tickets.to_string(),
                "alert_workflows" => repo::workflows(repo),
                "fix_cancel_after_secs" => repo.fix_cancel_after_secs.to_string(),
                "share_percent" => repo.share_percent.to_string(),
                "share_milestones" => {
                    let names = repo.share_milestones.iter().cloned().map(Into::into);
                    written(&toml::Value::Array(names.collect())).unwrap_or_default()
                }
                "ci_start_minutes" => repo.ci_start_minutes.to_string(),
                "overlap_wait_minutes" => repo.overlap_wait_minutes.to_string(),
                "failure_group_hours" => repo.failure_group_hours.to_string(),
                "pr_title" => template(&repo.pr_title.clone().unwrap_or_default()),
                "commit_message" => repo
                    .commit_message
                    .as_ref()
                    .map_or_else(|| "unset".to_string(), template),
                _ => String::new(),
            })
            .unwrap_or_default(),
        ["jobs", "job_timeout_secs"] => config.jobs.job_timeout_secs.to_string(),
        ["jobs", "check_timeout_secs"] => config.jobs.check_timeout_secs.to_string(),
        ["waits", "alert_after_minutes"] => config.waits.alert_after_minutes.to_string(),
        ["waits", "ci_minutes"] => config.waits.ci_minutes.to_string(),
        ["parks", "absent_minutes"] => config.parks.absent_minutes.to_string(),
        ["service", "host_alert_secs"] => config.service.host_alert_secs.to_string(),
        ["service", "lane_wait_move_secs"] => config.service.lane_wait_move_secs.to_string(),
        ["merge_lock_lease_secs"] => config.merge_lock_lease_secs.to_string(),
        ["alerts", "owner_after_minutes"] => config.alerts.owner_after_minutes.to_string(),
        ["alerts", "present_minutes"] => config.alerts.present_minutes.to_string(),
        // Unset, `host`'s.
        ["alerts", "yardd"] => written(
            &config
                .alerts
                .yardd
                .as_ref()
                .unwrap_or(&config.alerts.host)
                .value(),
        )
        .unwrap_or_default(),
        ["alerts", role] => config
            .alerts
            .roles()
            .iter()
            .find(|(name, _)| *name == role)
            .and_then(|(_, list)| written(&list.value()))
            .unwrap_or_default(),
        ["store", "wait_days"] => config.store.wait_days.to_string(),
        ["store", "github_call_days"] => config.store.github_call_days.to_string(),
        ["limits", name] => config
            .limits
            .get(name)
            .map(|n| n.to_string())
            .unwrap_or_default(),
        ["console", "stuck_minutes"] => config.stuck_minutes().to_string(),
        ["console", "silent_minutes"] => config.silent_minutes().to_string(),
        // Absent, the role `[tickets] unknown_filer` names hears the reply.
        ["console", "yardd_replies_to"] => written(&toml::Value::String(
            config
                .console
                .as_ref()
                .and_then(|console| console.yardd_replies_to.clone())
                .unwrap_or_else(|| config.tickets.unknown_filer.clone()),
        ))
        .unwrap_or_default(),
        ["console", "workflow_diff_max_lines"] => config
            .console
            .as_ref()
            .map_or(crate::config::DEFAULT_WORKFLOW_DIFF_MAX_LINES, |console| {
                console.workflow_diff_max_lines
            })
            .to_string(),
        ["dispatch_stop_after"] => config.dispatch_stop_after.to_string(),
        // With no [console] table, the defaults the upload check uses.
        ["console", name] => {
            let limits = config.file_limits();
            let kinds: Vec<crate::store::FileKind> = match &config.console {
                Some(console) => console.file_kinds.clone(),
                None => limits.kinds.into_iter().collect(),
            };
            match name {
                "file_max_bytes" => limits.max_bytes.to_string(),
                "files_max_total_bytes" => limits.max_total.to_string(),
                "file_kinds" => {
                    let words = kinds.iter().map(|kind| kind.word().into()).collect();
                    written(&toml::Value::Array(words)).unwrap_or_default()
                }
                _ => String::new(),
            }
        }
        _ => String::new(),
    }
}

/// `yard settings` as text: one line a key, `<key> = <value>`, then the
/// file's when a set value is in force, who set it, when and why, or why
/// it is ignored.
pub(crate) fn text(rows: &[Value], now: crate::types::Timestamp) -> String {
    let mut lines = Vec::new();
    for row in rows {
        let key = row["key"].as_str().unwrap_or_default();
        let value = row["value"].as_str().unwrap_or_default();
        let mut line = format!("{key} = {value}");
        if let Some(set) = row["set"].as_object() {
            let at = crate::types::Timestamp(set["at"].as_i64().unwrap_or_default());
            let who = format!(
                "set by {} at {}: {}",
                set["by"].as_str().unwrap_or_default(),
                crate::store::cards::when_words(at, now),
                set["why"].as_str().unwrap_or_default()
            );
            if let Some(decision) = set["decision"].as_i64() {
                line.push_str(&format!("; decision P-{decision}"));
            }
            match set["ignored"].as_str() {
                Some(why) => line.push_str(&format!(
                    "\tignored: {} ({who}); {why}",
                    set["value"].as_str().unwrap_or_default()
                )),
                None => line.push_str(&format!(
                    "\t(file: {}; {who})",
                    row["file"].as_str().unwrap_or_default()
                )),
            }
        }
        lines.push(line);
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests;
