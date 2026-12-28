//! Operating settings (`docs/design/settings.md`): the keys `yard set`
//! takes, the bound on each, the pool a set model list names its models
//! from, and the config in force: the file with every set value applied.
//!
//! The file gives each default; a stored value replaces it at its next use.
//! A pass takes the config in force when it starts, so a running job keeps
//! what it started with and the next job takes the new value.
//!
//! Holds: Operating settings (`docs/design/settings.md`): the keys `yard set`
//! takes and their bounds, the pool, the config in force (the file with every
//! set value), the check at start.
//!
//! Edit it for: A key joining the list, a bound.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use serde_json::{Value, json};

use crate::config::{Config, Model, Step};
use crate::store::{SettingEvent, SettingRow, Store, StoreError};
use crate::types::Tier;

mod approval;
mod limits;
mod repo;

pub use approval::{decision_needed, set_decided};

/// The longest `--why`, in bytes.
pub const WHY_MAX: usize = 200;

/// The steps of `[models]` a set list may replace.
const STEPS: [&str; 7] = [
    "diagnose",
    "build",
    "review",
    "behaviour",
    "questions",
    "fix",
    "verify",
];

/// The keys that are numbers or role names, with their bounds.
const FIXED: [(&str, Bound); 26] = [
    ("jobs.job_timeout_secs", Bound::Range(60, 86_400)),
    ("jobs.check_timeout_secs", Bound::Range(60, 86_400)),
    ("waits.alert_after_minutes", Bound::AtLeast(1)),
    ("waits.ci_minutes", Bound::AtLeast(1)),
    ("parks.absent_minutes", Bound::AtLeast(1)),
    ("service.host_alert_secs", Bound::AtLeast(1)),
    (
        "service.lane_wait_move_secs",
        Bound::OffOrRange(300, 86_400),
    ),
    ("alerts.host", Bound::Role),
    ("alerts.github_repo", Bound::Role),
    ("alerts.ci_queued", Bound::Role),
    ("alerts.activation_failed", Bound::Role),
    ("alerts.token_cap", Bound::Role),
    ("alerts.yardd", Bound::Role),
    ("alerts.owner_after_minutes", Bound::AtLeast(1)),
    ("alerts.present_minutes", Bound::AtLeast(1)),
    ("store.wait_days", Bound::Range(1, 90)),
    ("store.github_call_days", Bound::AtLeast(1)),
    // `Limits::BOUNDS`, which a load holds; a test keeps the two alike.
    ("limits.pass_errors", Bound::Range(1, 20)),
    ("limits.no_progress", Bound::Range(2, 20)),
    ("limits.merge_refusals", Bound::Range(1, 50)),
    ("limits.spend_factor", Bound::Range(1, 20)),
    ("limits.saved_work_days", Bound::AtLeast(1)),
    ("limits.git_timeout_secs", Bound::Range(30, 7200)),
    ("limits.github_timeout_secs", Bound::Range(5, 300)),
    ("merge_lock_lease_secs", Bound::Range(60, 600)),
    ("dispatch_stop_after", Bound::Range(2, 50)),
];

/// 1 KiB, 100 MiB and 10 GiB: the bounds on the file keys (D-324-1).
const KIB: i64 = 1024;
const MIB: i64 = 1024 * KIB;
const GIB: i64 = 1024 * MIB;

/// The `[console]` keys, set only when the file has a `[console]` table.
/// `files_max_total_bytes` is also at least `file_max_bytes` in force,
/// which the merged check holds ([`merged`]).
const CONSOLE: [(&str, Bound); 7] = [
    ("console.stuck_minutes", Bound::AtLeast(5)),
    ("console.silent_minutes", Bound::Range(10, 1440)),
    ("console.yardd_replies_to", Bound::OneRole),
    ("console.workflow_diff_max_lines", Bound::AtLeast(20)),
    ("console.file_max_bytes", Bound::Range(KIB, 100 * MIB)),
    ("console.files_max_total_bytes", Bound::Range(KIB, 10 * GIB)),
    ("console.file_kinds", Bound::Kinds),
];

/// The keys of a `[repos.<name>]` table an operating setting may set.
///
/// These are the own-repo operating keys; approval depends on the change
/// (`approval`, settings.md, Repo settings).
const REPO_KEYS: [(&str, Bound); 17] = [
    ("pr_title", Bound::Template),
    ("commit_message", Bound::Template),
    ("overlap_wait_minutes", Bound::AtLeast(0)),
    ("failure_group_hours", Bound::AtLeast(0)),
    ("ci_start_minutes", Bound::AtLeast(1)),
    ("fix_cancel_after_secs", Bound::AtLeast(1)),
    ("share_milestones", Bound::Names),
    ("share_percent", Bound::Range(0, 90)),
    ("pull_requests.labels", Bound::Names),
    ("pull_requests.draft", Bound::RepoValue),
    ("pull_requests.draft_checks", Bound::Names),
    ("split_lines", Bound::RepoValue),
    ("merge_method", Bound::RepoValue),
    ("close_issue", Bound::RepoValue),
    ("file_flake_tickets", Bound::RepoValue),
    ("alert_workflows", Bound::RepoValue),
    ("deep_paths", Bound::Names),
];

/// The list of keys a refusal names.
pub const LIST: &str = "models.<step> and models.<step>.<small|normal|deep> (steps: diagnose, \
     build, review, behaviour, questions, fix, verify), roles.<name>.model, \
     jobs.job_timeout_secs, jobs.check_timeout_secs, waits.alert_after_minutes, \
     waits.ci_minutes, parks.absent_minutes, service.host_alert_secs, \
     service.lane_wait_move_secs, repos.<name>.ci_start_minutes, repos.<name>.fix_cancel_after_secs, \
     repos.<name>.share_milestones, repos.<name>.share_percent, repos.<name>.pr_title, \
     repos.<name>.commit_message, repos.<name>.overlap_wait_minutes, \
     repos.<name>.failure_group_hours, repos.<name>.pull_requests.labels, \
     repos.<name>.pull_requests.draft, repos.<name>.pull_requests.draft_checks, \
     repos.<name>.split_lines, repos.<name>.merge_method, repos.<name>.close_issue, \
     repos.<name>.file_flake_tickets, repos.<name>.alert_workflows, repos.<name>.deep_paths, \
     alerts.host, alerts.github_repo, \
     alerts.ci_queued, alerts.activation_failed, alerts.token_cap, alerts.yardd, alerts.owner_after_minutes, \
     alerts.present_minutes, store.wait_days, store.github_call_days, limits.pass_errors, \
     limits.no_progress, limits.merge_refusals, limits.spend_factor, limits.saved_work_days, \
     limits.git_timeout_secs, limits.github_timeout_secs, merge_lock_lease_secs, \
     console.stuck_minutes, console.silent_minutes, \
     console.yardd_replies_to, console.workflow_diff_max_lines, console.file_max_bytes, console.files_max_total_bytes, console.file_kinds, \
     dispatch_stop_after";

/// What a set value may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bound {
    /// A list of model names from the pool.
    Models,
    /// A whole number from the first to the second.
    Range(i64, i64),
    /// A whole number, at least this.
    AtLeast(i64),
    /// 0, which turns the thing off, or a whole number from the first to
    /// the second.
    OffOrRange(i64, i64),
    /// A configured role's name, or a non-empty list of them.
    Role,
    /// One configured role's name.
    OneRole,
    /// A non-empty list of the kinds of file the console knows.
    Kinds,
    /// A list of names, each once; it may be empty.
    Names,
    /// A PR title or commit subject template with no CI skip marker.
    Template,
    /// Checked by config load, including nested workflow tables.
    RepoValue,
}

impl Bound {
    /// The bound in words, as the console's Settings rows show it.
    fn words(self) -> String {
        match self {
            Bound::RepoValue => "as config load checks it".to_string(),
            Bound::Models => "model names from the file's pool".to_string(),
            Bound::Range(low, high) => format!("{low} to {high}"),
            Bound::AtLeast(low) => format!("at least {low}"),
            Bound::OffOrRange(low, high) => format!("0 (off), or {low} to {high}"),
            Bound::Role => "a configured role's name, or a list of them".to_string(),
            Bound::OneRole => "a configured role's name".to_string(),
            Bound::Kinds => format!("one or more of {}", kind_words()),
            Bound::Names => "a list of names, or []".to_string(),
            Bound::Template => {
                "a one-line template over {id}, {title} and {issue}, with no CI skip marker"
                    .to_string()
            }
        }
    }
}

/// The kinds of file the console knows, by word.
fn kind_words() -> String {
    crate::store::FileKind::ALL
        .map(|kind| kind.word())
        .join(", ")
}

/// An operating key, read against the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// As typed: `models.fix`.
    pub name: String,
    /// Its path in the file.
    path: Vec<String>,
    bound: Bound,
    /// For `models.<step>.<tier>`: the tier, set inside the step's tiers.
    tier: Option<Tier>,
}

impl Key {
    /// `name` as an operating key of `file`; refused, naming the list, when
    /// it is not one.
    pub fn of(file: &Config, name: &str) -> Result<Key, String> {
        let not_one =
            || format!("{name} is not an operating setting: yard set takes {LIST} (settings.md)");
        let key = |path: Vec<&str>, bound, tier| Key {
            name: name.to_string(),
            path: path.into_iter().map(str::to_string).collect(),
            bound,
            tier,
        };
        if let Some((_, bound)) = FIXED.iter().find(|(fixed, _)| *fixed == name) {
            return Ok(key(name.split('.').collect(), *bound, None));
        }
        if let Some(removed) = name
            .strip_prefix("owner.")
            .filter(|rest| crate::config::REMOVED_OWNER_KEYS.contains(rest))
        {
            return Err(crate::config::removed_owner_key(removed));
        }
        if let Some(console) = console_key(name) {
            if file.console.is_none() {
                return Err(format!(
                    "{name}: the file has no [console] table, so there is no console to set"
                ));
            }
            return Ok(console);
        }
        if let Some(rest) = name.strip_prefix("models.") {
            let (step, tier) = match rest.split_once('.') {
                Some((step, tier)) => (step, Some(tier)),
                None => (rest, None),
            };
            if !STEPS.contains(&step) {
                return Err(not_one());
            }
            let tier = match tier {
                None => None,
                Some(word) => Some(
                    Tier::ALL
                        .into_iter()
                        .find(|tier| tier.to_string() == word)
                        .ok_or_else(not_one)?,
                ),
            };
            return Ok(key(vec!["models", step], Bound::Models, tier));
        }
        if let Some(role) = name
            .strip_prefix("roles.")
            .and_then(|rest| rest.strip_suffix(".model"))
        {
            if !file.roles.iter().flatten().any(|(named, _)| named == role) {
                return Err(format!(
                    "{name}: the file has no [roles.{role}] table, so {role} has no model to set"
                ));
            }
            return Ok(key(vec!["roles", role, "model"], Bound::Models, None));
        }
        if let Some((repo, field)) = repo::split(file, name) {
            let Some((_, bound)) = REPO_KEYS.iter().find(|(known, _)| *known == field) else {
                return Err(repo::refusal(name, field));
            };
            return Ok(key(vec!["repos", repo, field], *bound, None));
        }
        if let Some((repo, _)) = name
            .strip_prefix("repos.")
            .and_then(|rest| rest.rsplit_once('.'))
        {
            return Err(format!("{name}: repo {repo} is not in the file's [repos]"));
        }
        Err(not_one())
    }

    /// Every operating key of `file`: the fixed ones, each step, each role
    /// with a table and each repo.
    pub fn all(file: &Config) -> Vec<Key> {
        let steps = STEPS.iter().map(|step| format!("models.{step}"));
        // A step whose tiers differ in the file is also set tier by tier,
        // so each tier's value is listed.
        let tiers: Vec<String> = STEPS
            .iter()
            .filter_map(|name| Some((name, step_of(file, name)?)))
            .filter(|(_, step)| {
                let names = |tier: Tier| -> Vec<String> {
                    step.get(tier).iter().map(|m| m.model.clone()).collect()
                };
                Tier::ALL
                    .iter()
                    .any(|tier| names(*tier) != names(Tier::Small))
            })
            .flat_map(|(name, _)| Tier::ALL.map(|tier| format!("models.{name}.{tier}")))
            .collect();
        let roles = file
            .roles
            .iter()
            .flatten()
            .map(|(role, _)| format!("roles.{role}.model"));
        let repos = file
            .repos
            .keys()
            .flat_map(|repo| REPO_KEYS.map(|(field, _)| format!("repos.{repo}.{field}")));
        let fixed = FIXED
            .iter()
            .chain(&CONSOLE)
            .map(|(name, _)| name.to_string());
        steps
            .chain(tiers)
            .chain(roles)
            .chain(fixed)
            .chain(repos)
            .filter_map(|name| Key::of(file, &name).ok())
            .collect()
    }

    /// `text`, a TOML value, held to the key's bound: the value as it is
    /// put in the file, a model list with each name's whole entry.
    fn value(&self, file: &Config, text: &str) -> Result<toml::Value, String> {
        let name = &self.name;
        let value = parse_value(text).map_err(|error| format!("{name}: {error}"))?;
        match self.bound {
            Bound::RepoValue => Ok(value),
            Bound::Models => {
                // A role may have no model: `[]` takes its list away
                // (console-api.md, Settings, `model`'s "None").
                let none = self.path[0] == "roles";
                let names = value
                    .as_array()
                    .filter(|list| none || !list.is_empty())
                    .and_then(|list| {
                        list.iter()
                            .map(toml::Value::as_str)
                            .collect::<Option<Vec<_>>>()
                    })
                    .ok_or_else(|| {
                        format!(
                            "{name} is a list of model names, such as [\"model-a\", \"model-b\"]: \
                             each name's entry is the file's"
                        )
                    })?;
                let mut seen = BTreeSet::new();
                let mut entries = Vec::new();
                for model in names {
                    if !seen.insert(model) {
                        return Err(format!("{name} names model {model:?} twice"));
                    }
                    entries.push(entry_value(&entry_of(file, model)?));
                }
                Ok(toml::Value::Array(entries))
            }
            Bound::Range(low, high) => match value.as_integer() {
                Some(n) if (low..=high).contains(&n) => Ok(value),
                _ => Err(format!(
                    "{name} is a whole number from {low} to {high}; {text} is not"
                )),
            },
            Bound::AtLeast(low) => match value.as_integer() {
                Some(n) if n >= low => Ok(value),
                _ => Err(format!(
                    "{name} is a whole number, at least {low}; {text} is not"
                )),
            },
            Bound::OffOrRange(low, high) => match value.as_integer() {
                Some(n) if n == 0 || (low..=high).contains(&n) => Ok(value),
                _ => Err(format!(
                    "{name} is 0, which turns it off, or a whole number from {low} to {high}; \
                     {text} is not"
                )),
            },
            Bound::OneRole => match value.as_str() {
                Some(role) if file.role_names().contains(&role) => Ok(value),
                _ => Err(format!(
                    "{name} is a configured role's name ({}); {text} is not",
                    file.role_names().join(", ")
                )),
            },
            Bound::Role => {
                let roles = file.role_names();
                let named: Option<Vec<&str>> = match &value {
                    toml::Value::Array(list) => list.iter().map(toml::Value::as_str).collect(),
                    one => one.as_str().map(|role| vec![role]),
                };
                match named {
                    Some(named)
                        if !named.is_empty() && named.iter().all(|role| roles.contains(role)) =>
                    {
                        Ok(value)
                    }
                    _ => Err(format!(
                        "{name} is a configured role's name, or a list of them ({}); {text} is not",
                        roles.join(", ")
                    )),
                }
            }
            Bound::Names => {
                repo::file_entries(file, &self.path, &value)?;
                let names = value
                    .as_array()
                    .and_then(|list| {
                        list.iter()
                            .map(toml::Value::as_str)
                            .collect::<Option<Vec<_>>>()
                    })
                    .ok_or_else(|| {
                        format!(
                            "{name} is a list of names, such as [\"one\", \"two\"], or []; \
                             {text} is not"
                        )
                    })?;
                let mut seen = BTreeSet::new();
                match names.iter().find(|name| !seen.insert(**name)) {
                    Some(twice) => Err(format!("{name} names {twice:?} twice")),
                    None => Ok(value),
                }
            }
            Bound::Template => repo::template(name, &value).map(|()| value),
            Bound::Kinds => {
                let words = value
                    .as_array()
                    .filter(|list| !list.is_empty())
                    .and_then(|list| {
                        list.iter()
                            .map(toml::Value::as_str)
                            .collect::<Option<Vec<_>>>()
                    })
                    .filter(|words| {
                        words
                            .iter()
                            .all(|word| crate::store::FileKind::from_word(word).is_some())
                    })
                    .ok_or_else(|| {
                        format!(
                            "{name} is a list of one or more of {}; {text} is not",
                            kind_words()
                        )
                    })?;
                let mut seen = BTreeSet::new();
                match words.iter().find(|word| !seen.insert(**word)) {
                    Some(word) => Err(format!("{name} names {word:?} twice")),
                    None => Ok(value),
                }
            }
        }
    }

    /// The key's bound in words.
    pub fn bound(&self) -> String {
        self.bound.words()
    }

    /// How the console edits the value (console-api.md, `GET /api/settings`,
    /// `input`): the control and the values it may reach, the same bound
    /// [`Key::value`] holds. `config` is the config in force, for the bound
    /// that follows another value (`console.files_max_total_bytes`).
    pub fn input(&self, file: &Config, config: &Config) -> Value {
        let models = || {
            pool(file)
                .iter()
                .map(|entry| {
                    json!({
                        "name": entry.model,
                        "display": entry.display.as_deref().unwrap_or(&entry.model),
                        "family": entry.family,
                    })
                })
                .collect::<Vec<_>>()
        };
        let roles = || file.role_names();
        let (min, max) = match self.bound {
            Bound::Models if self.path[0] == "roles" => {
                return json!({"kind": "model", "choices": models()});
            }
            Bound::Models => {
                let mut input = json!({"kind": "models", "choices": models()});
                if let Some(family) = self.family_rule(config) {
                    input["family"] = family;
                }
                return input;
            }
            // Alerts go to a role, or to a list of them: the first takes the
            // alert, the rest get copies.
            Bound::Role => return json!({"kind": "role", "choices": roles(), "many": true}),
            Bound::OneRole => return json!({"kind": "role", "choices": roles()}),
            // No control of the app's edits a list of names, and an app
            // shows a row without one as it is.
            Bound::Names => return Value::Null,
            // Nor a template.
            Bound::Template | Bound::RepoValue => return Value::Null,
            Bound::Kinds => {
                let kinds = crate::store::FileKind::ALL.map(|kind| kind.word());
                return json!({"kind": "kinds", "choices": kinds});
            }
            Bound::Range(low, high) | Bound::OffOrRange(low, high) => (low, Some(high)),
            Bound::AtLeast(low) => (low, None),
        };
        if self.name.ends_with("_bytes") {
            // The most `files/` holds is at least the largest file in force.
            let limits = config.file_limits();
            let (min, max) = match self.name.as_str() {
                "console.files_max_total_bytes" => {
                    (min.max(i64::try_from(limits.max_bytes).unwrap_or(min)), max)
                }
                // ... and a file is at most what `files/` may hold.
                "console.file_max_bytes" => (
                    min,
                    max.map(|max| max.min(i64::try_from(limits.max_total).unwrap_or(max))),
                ),
                _ => (min, max),
            };
            return json!({"kind": "bytes", "min": min, "max": max});
        }
        let unit = [
            ("_secs", "seconds"),
            ("_minutes", "minutes"),
            ("_days", "days"),
            ("_hours", "hours"),
            ("_pct", "percent"),
            ("_percent", "percent"),
        ]
        .iter()
        .find(|(end, _)| self.name.ends_with(end))
        .map_or("count", |(_, unit)| unit);
        let mut input = json!({"kind": "int", "min": min, "max": max, "unit": unit});
        if matches!(self.bound, Bound::OffOrRange(..)) {
            // 0 turns the setting off; it lies outside min..max.
            input["off"] = json!(true);
        }
        input
    }

    /// The family rule a model list is held to (`check_families`), for the
    /// app to keep an offered edit inside it (console-api.md, `models`'
    /// `family`): what the list may not leave out, from the config in force.
    ///
    /// A build or fix list gives `authors`, the families of the author
    /// lists this key leaves as they are, and `reviews`, every review,
    /// behaviour and verify list's families: each needs a family outside
    /// the authors' once the edit is in. A review, behaviour or verify list
    /// gives `authors`, every author list's families: the edit needs one
    /// outside them. `None` for a step the rule does not name.
    fn family_rule(&self, config: &Config) -> Option<Value> {
        // Under `prefer_different` config load bars no list for its families.
        if config.models.review_family == crate::config::ReviewFamily::PreferDifferent {
            return None;
        }
        if self.path[0] != "models" {
            return None;
        }
        let step = self.path[1].as_str();
        let families = |step: &Step, tier: Tier| -> Vec<String> {
            step.get(tier).iter().map(|e| e.family.clone()).collect()
        };
        let lists = |names: &[&str]| -> Vec<Vec<String>> {
            names
                .iter()
                .filter_map(|name| step_of(config, name))
                .flat_map(|step| Tier::ALL.map(|tier| families(step, tier)))
                .collect()
        };
        match step {
            "build" | "fix" => {
                let kept: Vec<String> = ["build", "fix"]
                    .iter()
                    .filter_map(|name| Some((*name, step_of(config, name)?)))
                    .flat_map(|(name, other)| {
                        Tier::ALL
                            .into_iter()
                            .filter(move |tier| {
                                name != step || self.tier.is_some_and(|set| set != *tier)
                            })
                            .flat_map(|tier| families(other, tier))
                    })
                    .collect();
                Some(json!({
                    "as": "author",
                    "authors": kept,
                    "reviews": lists(&["review", "behaviour", "verify"]),
                }))
            }
            "review" | "behaviour" | "verify" => {
                let authors: Vec<String> = lists(&["build", "fix"]).into_iter().flatten().collect();
                Some(json!({"as": "reviewer", "authors": authors}))
            }
            _ => None,
        }
    }
}

/// The models a set list may name, each with its whole entry: the file's
/// `[[models.pool]]`, then each other name the file's model lists give one
/// entry ([`entry_of`]), in the file's order.
pub fn pool(file: &Config) -> Vec<Model> {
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
pub fn entry_of(file: &Config, model: &str) -> Result<Model, String> {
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
pub fn in_force(file: &Config, store: &Store) -> Result<Config, StoreError> {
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
pub fn file_limits(file: &Config, store: &Store) -> crate::store::FileLimits {
    match in_force(file, store) {
        Ok(config) => config.file_limits(),
        Err(error) => {
            eprintln!("yardd: reading the set values for a file's limits: {error}");
            file.file_limits()
        }
    }
}

/// What a launch is handed: a callback given the runner to use.
pub type Launch<'l> = &'l mut dyn FnMut(&dyn crate::ports::job_runner::JobRunner);

/// A launch's runner source for [`crate::ports::job_runner::FreshJobs`]:
/// each call reads the values in force now ([`in_force`]) and runs `build`
/// with them; `false`, `build` not run, when no read has ever succeeded.
pub fn fresh<'a>(
    file: &'a Config,
    store: &'a Store,
    build: impl Fn(&Config, Launch<'_>) -> bool + 'a,
) -> impl Fn(Launch<'_>) -> bool + 'a {
    move |launch| match in_force(file, store) {
        Ok(now) => build(&now, launch),
        Err(error) => {
            eprintln!("yardd: reading the set values for a launch: {error}");
            false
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
pub struct NewlyIgnored {
    pub key: String,
    pub reason: String,
}

/// Apply the file, returning newly ignored values and telling the chief once.
pub fn at_start_with_ignored(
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

pub fn at_start(file: &Config, store: &Store) -> Result<Config, StoreError> {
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
pub fn dry_run(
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
pub fn shadowed(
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
pub fn view(file: &Config, store: &Store) -> Result<Vec<Value>, StoreError> {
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
pub fn operating(file: &Config, store: &Store) -> Result<Vec<Value>, StoreError> {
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

/// A `[console]` key read whether or not the file has the table, for the
/// console's defaults; `None` for any other name.
fn console_key(name: &str) -> Option<Key> {
    CONSOLE
        .iter()
        .find(|(console, _)| *console == name)
        .map(|(name, bound)| Key {
            name: name.to_string(),
            path: name.split('.').map(str::to_string).collect(),
            bound: *bound,
            tier: None,
        })
}

/// A value the console sends as JSON (a whole number, a name, or a list of
/// them), as the TOML text `yard set` takes; `None` for anything else.
pub fn toml_text(value: &Value) -> Option<String> {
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
pub fn text(rows: &[Value], now: crate::types::Timestamp) -> String {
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
mod tests {
    use super::*;
    use crate::ports::job_runner::JobKind;
    use crate::store::ADMIN;
    use crate::store::testing::store;
    use std::path::Path;

    /// The example file, with `extra` appended.
    fn file(extra: &str) -> Config {
        let text =
            crate::config::testing::own_roles(&(crate::config::testing::full("yard.db") + extra));
        Config::parse(&text, Path::new("/srv/yard")).unwrap()
    }

    const POOL: &str = "\n[[models.pool]]\nmodel = \"model-b\"\neffort = \"high\"\n\
                        family = \"family-b\"\n\n[[models.pool]]\nmodel = \"claude-x\"\n\
                        family = \"family-c\"\nprovider = \"claude\"\n\n\
                        [[models.pool]]\nmodel = \"model-a\"\nfamily = \"family-a\"\n";

    fn refusal(result: Result<SettingEvent, StoreError>) -> String {
        match result {
            Err(StoreError::SettingRefused(why)) => why,
            other => panic!("not refused: {other:?}"),
        }
    }

    fn names(config: &Config, kind: JobKind, tier: Tier) -> Vec<String> {
        crate::cli::models(&config.models)[&(kind, tier)]
            .iter()
            .map(|entry| entry.model.clone())
            .collect()
    }

    #[test]
    fn a_key_not_on_the_list_is_refused_naming_the_list() {
        let (store, _) = store();
        let file = file("");
        for key in [
            "database",
            "jobs.path",
            "models.pool",
            "models.fix.huge",
            "roles.flywheel.may",
            "hosts.lane-host.lanes",
        ] {
            let why = refusal(set(&file, &store, key, Some("1"), "flywheel", "w"));
            assert!(why.contains("not an operating setting"), "{key}: {why}");
            assert!(why.contains("models.<step>") && why.contains("store.wait_days"));
        }
        assert!(store.settings().unwrap().is_empty());
    }

    #[test]
    fn a_removed_owner_permission_key_is_refused_naming_t_1183() {
        let (store, _) = store();
        let file = file("");
        for key in ["owner.permission_wait_secs", "owner.permission_open"] {
            let why = refusal(set(&file, &store, key, Some("1"), "flywheel", "w"));
            assert!(
                why.contains("is removed") && why.contains("t-1183"),
                "{key}: {why}"
            );
        }
        assert!(store.settings().unwrap().is_empty());
    }

    #[test]
    fn the_pool_loads_and_a_name_twice_in_it_fails_the_load() {
        let file = file(POOL);
        assert_eq!(file.models.pool.len(), 3);
        assert_eq!(file.models.pool[1].provider.as_deref(), Some("claude"));
        let text = crate::config::testing::full("yard.db")
            + "\n[[models.pool]]\nmodel = \"x\"\nfamily = \"a\"\n\n[[models.pool]]\nmodel = \"x\"\nfamily = \"b\"\n";
        let error = Config::parse(&text, Path::new("/srv")).unwrap_err();
        assert!(
            error.to_string().contains("lists model \"x\" twice"),
            "{error}"
        );
    }

    /// A model marked equal on one list and not on another is one entry, and
    /// a set list carries no mark: it is in strict order.
    #[test]
    fn a_set_list_drops_the_equal_mark_and_the_mark_makes_no_second_entry() {
        let model = |name: &str, equal: bool| Model {
            model: name.to_string(),
            effort: None,
            family: "family-a".to_string(),
            provider: None,
            quota_key: None,
            display: None,
            harness: None,
            equal,
        };
        let mut file = file("");
        let step = |list: Vec<Model>| {
            Step(crate::config::Tiers {
                small: list.clone(),
                normal: list.clone(),
                deep: list,
            })
        };
        file.models.build = step(vec![model("model-a-1", false), model("model-a-2", true)]);
        file.models.fix = step(vec![model("model-a-2", false)]);
        assert_eq!(
            entry_of(&file, "model-a-2").unwrap(),
            model("model-a-2", false)
        );
        let value = entry_value(&model("model-a-2", true));
        assert!(value.get("equal").is_none(), "{value:?}");
    }

    #[test]
    fn a_set_model_list_takes_each_entry_from_the_file() {
        let (store, _) = store();
        let file = file(POOL);
        let event = set(
            &file,
            &store,
            "models.review",
            Some("[ \"claude-x\", \"model-b\" ]"),
            "flywheel",
            "quota",
        )
        .unwrap();
        assert_eq!(event.payload["to"], "[\"claude-x\", \"model-b\"]");
        let config = in_force(&file, &store).unwrap();
        for tier in Tier::ALL {
            let list = config.models.review.get(tier);
            // From the pool, whole: the family, provider and effort are the
            // file's, never the caller's.
            assert_eq!(list[0], file.models.pool[1]);
            assert_eq!(list[1], file.models.pool[0]);
        }
        // Without a pool row, the one entry the lists give.
        set(
            &file,
            &store,
            "models.fix",
            Some("[\"model-a-large\"]"),
            "flywheel",
            "w",
        )
        .unwrap();
        let config = in_force(&file, &store).unwrap();
        assert_eq!(
            config.models.fix.get(Tier::Small)[0],
            file.models.build.get(Tier::Deep)[0]
        );
    }

    #[test]
    fn a_model_the_file_does_not_hold_or_holds_two_ways_is_refused() {
        let (store, _) = store();
        let file = file("");
        let why = refusal(set(
            &file,
            &store,
            "models.fix",
            Some("[\"gpt-9\"]"),
            "flywheel",
            "w",
        ));
        assert!(why.contains("\"gpt-9\" is not in the file"), "{why}");
        // model-b is written with no effort and with effort high, and the
        // pool does not list it.
        let why = refusal(set(
            &file,
            &store,
            "models.review",
            Some("[\"model-b\"]"),
            "flywheel",
            "w",
        ));
        assert!(
            why.contains("differing entries") && why.contains("[[models.pool]]"),
            "{why}"
        );
        for value in ["[]", "\"model-a\"", "[1]", "[\"model-a\", \"model-a\"]"] {
            refusal(set(
                &file,
                &store,
                "models.fix",
                Some(value),
                "flywheel",
                "w",
            ));
        }
        assert!(store.settings().unwrap().is_empty());
        assert!(store.setting_events().unwrap().is_empty());
    }

    #[test]
    fn a_list_that_leaves_review_on_the_authors_family_is_refused_with_the_load_message() {
        let (store, _) = store();
        let file = file(POOL);
        // The review lists are family-b; a build on family-b leaves none.
        for key in ["models.build", "models.build.deep"] {
            let why = refusal(set(
                &file,
                &store,
                key,
                Some("[\"model-b\"]"),
                "flywheel",
                "w",
            ));
            assert!(
                why.contains("does not load")
                    && why.contains("has no entry of a family outside the build and fix lists"),
                "{key}: {why}"
            );
        }
        let why = refusal(set(
            &file,
            &store,
            "models.verify.small",
            Some("[\"model-a\"]"),
            "flywheel",
            "w",
        ));
        assert!(why.contains("[models] verify at tier small"), "{why}");
        assert!(store.settings().unwrap().is_empty());
        assert!(store.setting_events().unwrap().is_empty());
        // One tier alone, the others kept.
        set(
            &file,
            &store,
            "models.review.deep",
            Some("[\"claude-x\"]"),
            "flywheel",
            "w",
        )
        .unwrap();
        let config = in_force(&file, &store).unwrap();
        assert_eq!(names(&config, JobKind::Review, Tier::Deep), ["claude-x"]);
        assert_eq!(names(&config, JobKind::Review, Tier::Small), ["model-b"]);
    }

    #[test]
    fn a_roles_model_is_set_from_the_file_and_only_for_a_role_with_a_table() {
        let (store, _) = store();
        let file =
            file("\n[roles.flywheel]\nmodel = { model = \"model-a\", family = \"family-a\" }\n");
        set(
            &file,
            &store,
            "roles.flywheel.model",
            Some("[\"model-a-small\"]"),
            "flywheel",
            "w",
        )
        .unwrap();
        let config = in_force(&file, &store).unwrap();
        let model = config.role("flywheel").model.unwrap();
        assert_eq!(model.get(Tier::Normal)[0].model, "model-a-small");
        let why = refusal(set(
            &file,
            &store,
            "roles.design.model",
            Some("[\"model-a\"]"),
            "flywheel",
            "w",
        ));
        assert!(why.contains("no [roles.design] table"), "{why}");
    }

    /// Every bound: the value at each edge is taken, one past it refused.
    #[test]
    fn each_bound_holds() {
        let file = file("\n[roles.coordinator]\n");
        let cases: &[(&str, &[&str], &[&str])] = &[
            (
                "jobs.job_timeout_secs",
                &["60", "86400"],
                &["59", "86401", "\"60\""],
            ),
            (
                "jobs.check_timeout_secs",
                &["60", "86400"],
                &["59", "86401"],
            ),
            (
                "waits.alert_after_minutes",
                &["1", "500"],
                &["0", "-1", "1.5"],
            ),
            ("waits.ci_minutes", &["1"], &["0"]),
            ("parks.absent_minutes", &["1"], &["0"]),
            ("service.host_alert_secs", &["1"], &["0"]),
            (
                "service.lane_wait_move_secs",
                &["0", "300", "86400"],
                &["1", "299", "86401", "-1"],
            ),
            ("repos.example/widgets.ci_start_minutes", &["1"], &["0"]),
            (
                "repos.example/widgets.fix_cancel_after_secs",
                &["1", "60"],
                &["0"],
            ),
            (
                "repos.example/widgets.share_percent",
                &["0", "25", "90"],
                &["-1", "91", "2.5"],
            ),
            (
                "repos.example/widgets.share_milestones",
                &["[]", "[\"app\", \"upkeep\"]"],
                &["\"app\"", "[1]", "[\"app\", \"app\"]"],
            ),
            ("alerts.owner_after_minutes", &["1"], &["0"]),
            ("alerts.present_minutes", &["1", "20"], &["0", "-1"]),
            ("store.wait_days", &["1", "90"], &["0", "91"]),
            ("store.github_call_days", &["1", "365"], &["0", "-1"]),
            ("dispatch_stop_after", &["2", "50"], &["1", "51"]),
            (
                "alerts.host",
                &["\"flywheel\"", "\"coordinator\""],
                &["\"nobody\"", "3"],
            ),
            ("alerts.github_repo", &["\"surveyor\""], &["\"owner\""]),
            ("alerts.ci_queued", &["\"switchyard\""], &["\"lane\""]),
            ("alerts.activation_failed", &["\"flywheel\""], &["\"\""]),
            ("alerts.token_cap", &["\"switchyard\""], &["\"x\""]),
            ("alerts.yardd", &["\"flywheel\""], &["\"x\""]),
        ];
        for (key, taken, refused) in cases {
            for value in *taken {
                let (store, _) = store();
                set(&file, &store, key, Some(value), "flywheel", "w")
                    .unwrap_or_else(|error| panic!("{key} = {value}: {error}"));
            }
            for value in *refused {
                let (store, _) = store();
                let why = refusal(set(&file, &store, key, Some(value), "flywheel", "w"));
                assert!(why.contains(key), "{key} = {value}: {why}");
                assert!(store.settings().unwrap().is_empty());
            }
        }
        let (store, _) = store();
        let why = refusal(set(
            &file,
            &store,
            "repos.nobody/else.ci_start_minutes",
            Some("5"),
            "flywheel",
            "w",
        ));
        assert!(why.contains("not in the file's [repos]"), "{why}");
    }

    #[test]
    fn a_set_value_keeps_the_loaded_templates() {
        let (store, _) = store();
        let mut file = file("");
        file.templates.pr = crate::templates::PrTemplate::parse("{link}\n\n{changed}\n").unwrap();
        set(
            &file,
            &store,
            "waits.ci_minutes",
            Some("30"),
            "flywheel",
            "slow",
        )
        .unwrap();
        let config = in_force(&file, &store).unwrap();
        assert_eq!(config.waits.ci_minutes, 30);
        assert_eq!(config.templates, file.templates);
        assert_ne!(config.templates, crate::templates::Templates::default());
    }

    #[test]
    fn a_set_value_is_in_force_and_a_clear_puts_the_files_back() {
        let (store, _) = store();
        let file = file("");
        set(
            &file,
            &store,
            "waits.ci_minutes",
            Some("90"),
            "switchyard",
            "slow CI",
        )
        .unwrap();
        set(
            &file,
            &store,
            "store.wait_days",
            Some("30"),
            "flywheel",
            "disk",
        )
        .unwrap();
        set(
            &file,
            &store,
            "alerts.host",
            Some("\"flywheel\""),
            "flywheel",
            "w",
        )
        .unwrap();
        set(
            &file,
            &store,
            "jobs.job_timeout_secs",
            Some("7200"),
            "flywheel",
            "w",
        )
        .unwrap();
        let config = in_force(&file, &store).unwrap();
        assert_eq!(config.waits.ci_minutes, 90);
        assert_eq!(config.store.wait_days, 30);
        assert_eq!(config.alerts.host, "flywheel");
        assert_eq!(config.jobs.job_timeout_secs, 7200);
        assert_eq!(config.database, file.database);
        let rows = view(&file, &store).unwrap();
        let row = rows
            .iter()
            .find(|row| row["key"] == "waits.ci_minutes")
            .unwrap();
        assert_eq!(row["value"], "90");
        assert_eq!(row["file"], file.waits.ci_minutes.to_string());
        assert_eq!(row["set"]["by"], "switchyard");
        assert_eq!(row["set"]["why"], "slow CI");
        let shown = text(&rows, store.now());
        assert!(
            shown.contains("waits.ci_minutes = 90\t(file: 60; set by switchyard"),
            "{shown}"
        );
        assert!(shown.contains("models.fix = "), "{shown}");
        assert!(shown.contains("alerts.present_minutes = 20"), "{shown}");
        set(&file, &store, "waits.ci_minutes", None, "flywheel", "green").unwrap();
        assert_eq!(
            in_force(&file, &store).unwrap().waits.ci_minutes,
            file.waits.ci_minutes
        );
        let why = refusal(set(
            &file,
            &store,
            "waits.ci_minutes",
            Some("5"),
            "flywheel",
            " ",
        ));
        assert!(why.contains("--why"), "{why}");
        let long = "x".repeat(WHY_MAX + 1);
        refusal(set(
            &file,
            &store,
            "waits.ci_minutes",
            Some("5"),
            "flywheel",
            &long,
        ));
    }

    /// `store.github_call_days` is an operating setting (settings.md): set,
    /// shown with the file's value, and cleared back to it (D21).
    #[test]
    fn store_github_call_days_is_set_shown_and_cleared() {
        let (store, _) = store();
        let file = file("");
        let row = |store: &Store| {
            view(&file, store)
                .unwrap()
                .into_iter()
                .find(|row| row["key"] == "store.github_call_days")
                .expect("the key is shown")
        };
        assert_eq!(row(&store)["value"], "30");
        set(
            &file,
            &store,
            "store.github_call_days",
            Some("7"),
            "flywheel",
            "disk",
        )
        .unwrap();
        assert_eq!(in_force(&file, &store).unwrap().store.github_call_days, 7);
        let shown = row(&store);
        assert_eq!(shown["value"], "7");
        assert_eq!(shown["file"], "30");
        set(
            &file,
            &store,
            "store.github_call_days",
            None,
            "flywheel",
            "done",
        )
        .unwrap();
        assert_eq!(in_force(&file, &store).unwrap().store.github_call_days, 30);
        assert_eq!(row(&store)["value"], "30");
    }

    /// The pass that started a job keeps the config it started with; the
    /// next pass reads the store again and its job takes the new list.
    #[test]
    fn the_next_job_takes_a_set_model_list_and_a_running_job_keeps_its_own() {
        let (store, _) = store();
        let file = file(POOL);
        let running = in_force(&file, &store).unwrap();
        assert_eq!(names(&running, JobKind::Fix, Tier::Normal), ["model-a"]);
        let event = set(
            &file,
            &store,
            "models.fix",
            Some("[\"model-a-large\", \"model-a\"]"),
            "flywheel",
            "claude weekly at 9%",
        )
        .unwrap();
        assert_eq!(
            event.payload,
            json!({"key": "models.fix", "from": null, "to": "[\"model-a-large\", \"model-a\"]",
                   "by": "flywheel", "why": "claude weekly at 9%", "decision": null})
        );
        let next = in_force(&file, &store).unwrap();
        assert_eq!(
            names(&next, JobKind::Fix, Tier::Normal),
            ["model-a-large", "model-a"]
        );
        assert_eq!(names(&running, JobKind::Fix, Tier::Normal), ["model-a"]);
        let cleared = set(&file, &store, "models.fix", None, "flywheel", "quota reset").unwrap();
        assert_eq!(cleared.payload["from"], "[\"model-a-large\", \"model-a\"]");
        assert_eq!(cleared.payload["to"], Value::Null);
        assert_eq!(
            names(
                &in_force(&file, &store).unwrap(),
                JobKind::Fix,
                Tier::Normal
            ),
            ["model-a"]
        );
    }

    /// A runner that picks from the models of the config it was built
    /// from and records the model each launch took.
    struct Picking {
        config: Config,
        launched: std::rc::Rc<std::cell::RefCell<Vec<(String, u64)>>>,
    }

    fn fix_spec() -> crate::ports::job_runner::JobSpec {
        crate::ports::job_runner::JobSpec {
            edit: false,
            quota: Default::default(),
            models: None,
            not_harness: Vec::new(),
            head: None,
            builds: None,
            command: None,
            token: None,
            slot: None,
            ticket: crate::types::TicketId(1),
            ticket_kind: crate::store::TicketKind::Task,
            kind: JobKind::Fix,
            worktree: Path::new("w").to_path_buf(),
            brief: String::new(),
            revision: 1,
            findings: Vec::new(),
            authors: Vec::new(),
            family_preference: None,
            builder: None,
            tier: Tier::Normal,
            repair: None,
            check_log: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            build_only: false,
            failed_first: Vec::new(),
            compare_base: false,
        }
    }

    impl crate::ports::job_runner::JobRunner for Picking {
        fn pick(
            &self,
            spec: &crate::ports::job_runner::JobSpec,
        ) -> Option<crate::ports::job_runner::Pick> {
            let models = crate::cli::models(&self.config.models);
            let list = models.get(&(spec.kind, spec.tier))?;
            Some(crate::ports::job_runner::live::pick_from(list, spec))
        }
        fn start(
            &self,
            key: &str,
            spec: &crate::ports::job_runner::JobSpec,
        ) -> Result<crate::ports::job_runner::JobHandle, crate::ports::PortError> {
            let chosen = self.pick(spec).and_then(|pick| pick.chosen).unwrap();
            self.launched
                .borrow_mut()
                .push((chosen.model, self.config.jobs.job_timeout_secs));
            Ok(crate::ports::job_runner::JobHandle(key.to_string()))
        }
        fn find(
            &self,
            _: &str,
        ) -> Result<Option<crate::ports::job_runner::JobHandle>, crate::ports::PortError> {
            Ok(None)
        }
        fn stop(&self, _: &str) -> Result<(), crate::ports::PortError> {
            Ok(())
        }
        fn wait(
            &self,
            _: &crate::ports::job_runner::JobHandle,
        ) -> Result<crate::ports::job_runner::JobState, crate::ports::PortError> {
            unreachable!()
        }
        fn result(
            &self,
            _: &crate::ports::job_runner::JobHandle,
        ) -> Result<crate::ports::job_runner::JobResult, crate::ports::PortError> {
            unreachable!()
        }
    }

    /// The jobs of one pass: the one running keeps its model, and the next
    /// launch in the same pass takes the list set meanwhile.
    #[test]
    fn a_launch_in_a_running_pass_takes_the_list_set_since_the_last() {
        let (store, _) = store();
        let file = file(POOL);
        let launched = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let held = Picking {
            config: in_force(&file, &store).unwrap(),
            launched: launched.clone(),
        };
        // The same source a live pass builds its launches from.
        let fresh = fresh(&file, &store, |config, launch| {
            launch(&Picking {
                config: config.clone(),
                launched: launched.clone(),
            });
            true
        });
        let jobs = crate::ports::job_runner::FreshJobs {
            held: &held,
            fresh: &fresh,
        };
        use crate::ports::job_runner::JobRunner;
        jobs.start("fix-1", &fix_spec()).unwrap();
        set(
            &file,
            &store,
            "models.fix",
            Some("[\"model-a-large\", \"model-a\"]"),
            "flywheel",
            "claude weekly at 9%",
        )
        .unwrap();
        // The job started before the set ran on its own model.
        assert_eq!(launched.borrow()[0].0, "model-a");
        jobs.start("fix-2", &fix_spec()).unwrap();
        assert_eq!(launched.borrow()[1].0, "model-a-large");
        assert_eq!(
            jobs.pick(&fix_spec()).unwrap().chosen.unwrap().model,
            "model-a-large"
        );
    }

    /// A read of the stored settings that fails after a good one leaves the
    /// stored model and timeout in force for the next launch; with no good
    /// read yet, the launch is not built and the error goes to the caller.
    #[test]
    fn a_failed_read_of_the_settings_keeps_the_last_read_for_the_next_launch() {
        let (store, _) = store();
        let file = file(POOL);
        set(
            &file,
            &store,
            "models.fix",
            Some("[\"model-a-large\"]"),
            "flywheel",
            "w",
        )
        .unwrap();
        set(
            &file,
            &store,
            "jobs.job_timeout_secs",
            Some("7200"),
            "flywheel",
            "w",
        )
        .unwrap();
        let launched = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let held = Picking {
            config: file.clone(),
            launched: launched.clone(),
        };
        let fresh = fresh(&file, &store, |config, launch| {
            launch(&Picking {
                config: config.clone(),
                launched: launched.clone(),
            });
            true
        });
        let jobs = crate::ports::job_runner::FreshJobs {
            held: &held,
            fresh: &fresh,
        };
        use crate::ports::job_runner::JobRunner;
        jobs.start("fix-1", &fix_spec()).unwrap();
        crate::store::testing::break_settings(&store);
        assert!(store.settings().is_err());
        jobs.start("fix-2", &fix_spec()).unwrap();
        let want = ("model-a-large".to_string(), 7200);
        assert_eq!(*launched.borrow(), [want.clone(), want]);
    }

    #[test]
    fn two_stores_on_one_database_share_one_build_of_the_merged_config() {
        use crate::dispatcher::counts;
        let dir = crate::testing::TempDir::new("settings", "shared-build");
        let mut file = file(POOL);
        file.database = dir.path().join("yard.db");
        let clock = Arc::new(crate::ports::clock::SystemClock);
        let one = Store::open(&file.database, clock.clone()).unwrap();
        let two = Store::open(&file.database, clock).unwrap();
        set(
            &file,
            &one,
            "jobs.job_timeout_secs",
            Some("7200"),
            "flywheel",
            "w",
        )
        .unwrap();

        let before = counts::now().configs_built;
        for store in [&one, &two] {
            assert_eq!(in_force(&file, store).unwrap().jobs.job_timeout_secs, 7200);
        }
        assert_eq!(counts::now().configs_built - before, 1);
    }

    #[test]
    fn a_failed_read_with_no_read_before_it_reaches_the_caller() {
        let (store, _) = store();
        let file = file(POOL);
        crate::store::testing::break_settings(&store);
        assert!(in_force(&file, &store).is_err());
    }

    #[test]
    fn a_stored_value_whose_key_the_file_lost_is_listed_with_its_reason() {
        let (store, _) = store();
        let with = file("");
        let repo = with.repos.keys().next().unwrap().clone();
        let key = format!("repos.{repo}.ci_start_minutes");
        set(&with, &store, &key, Some("7"), "flywheel", "slow ci").unwrap();
        let mut without = with.clone();
        without.repos.clear();
        at_start(&without, &store).unwrap();
        let rows = view(&without, &store).unwrap();
        let row = rows.iter().find(|row| row["key"] == key.as_str()).unwrap();
        assert_eq!(row["set"]["value"], "7");
        assert!(
            row["set"]["ignored"]
                .as_str()
                .is_some_and(|why| !why.is_empty())
        );
    }

    #[test]
    fn a_tier_specific_model_key_is_listed_when_the_file_gives_tiers_alone() {
        // The example file gives `fix` a different list for each tier.
        let file = file("");
        let keys: Vec<String> = Key::all(&file).into_iter().map(|key| key.name).collect();
        assert!(keys.contains(&"models.fix.small".to_string()), "{keys:?}");
    }

    /// An alert key shows as TOML a person can set again: a name, or a list
    /// of names; the console prefills it and `yard settings --set` takes it.
    #[test]
    fn an_alert_key_shows_as_a_toml_role_name_or_list() {
        let dir = crate::testing::TempDir::new("settings", "alert-list");
        let dir = dir.to_path_buf();
        std::fs::create_dir_all(dir.join("backups")).unwrap();
        let text = format!(
            "{}\n[roles]\nstandup_chair = \"ops\"\n\n[roles.ops]\n\n[roles.pace]\n",
            crate::config::testing::full("yard.db")
        );
        let file = crate::config::testing::parse(&crate::config::testing::team_alerts(&text), &dir)
            .unwrap();
        let clock: std::sync::Arc<dyn crate::ports::clock::Clock> = std::sync::Arc::new(
            crate::ports::clock::fake::FakeClock::new(crate::types::Timestamp(1_000)),
        );
        let store = Store::open_configured(&file, clock).unwrap();
        let row = |key: &str| {
            let rows = view(&file, &store).unwrap();
            rows.into_iter().find(|row| row["key"] == key).unwrap()
        };
        let before = row("alerts.host");
        assert_eq!(before["value"], "\"switchyard\"");
        assert_eq!(before["file"], "\"switchyard\"");
        let why = refusal(set(
            &file,
            &store,
            "alerts.host",
            Some("[\"ops\", \"nobody\"]"),
            "flywheel",
            "w",
        ));
        assert!(why.contains("nobody"), "{why}");
        set(
            &file,
            &store,
            "alerts.host",
            Some("[\"ops\", \"pace\"]"),
            "flywheel",
            "w",
        )
        .unwrap();
        let after = row("alerts.host");
        assert_eq!(after["value"], "[\"ops\", \"pace\"]");
        assert_eq!(after["file"], "\"switchyard\"");
        assert_eq!(
            in_force(&file, &store).unwrap().alerts.host.names(),
            ["ops", "pace"]
        );
        // What the console prefills is accepted as it stands.
        set(
            &file,
            &store,
            "alerts.host",
            Some(after["value"].as_str().unwrap()),
            "flywheel",
            "again",
        )
        .unwrap();
    }

    /// The store each request and pass opens routes alerts by the value
    /// in force.
    #[test]
    fn a_store_opened_routes_alerts_by_the_set_value() {
        let dir = crate::testing::TempDir::new("settings", "alerts");
        let dir = dir.to_path_buf();
        std::fs::create_dir_all(dir.join("backups")).unwrap();
        let text = crate::config::testing::team_alerts(&crate::config::testing::full("yard.db"));
        let file = Config::parse(&text, &dir).unwrap();
        let clock: std::sync::Arc<dyn crate::ports::clock::Clock> = std::sync::Arc::new(
            crate::ports::clock::fake::FakeClock::new(crate::types::Timestamp(1_000)),
        );
        let store = Store::open_configured(&file, clock.clone()).unwrap();
        assert_eq!(store.routing().alerts.host, "switchyard");
        set(
            &file,
            &store,
            "alerts.host",
            Some("\"flywheel\""),
            "flywheel",
            "w",
        )
        .unwrap();
        let again = Store::open_configured(&file, clock).unwrap();
        assert_eq!(again.routing().alerts.host, "flywheel");
        // A store kept open follows a later set once its routing is taken
        // again, as the dispatcher does each tick.
        let mut kept = again;
        set(
            &file,
            &store,
            "alerts.host",
            Some("\"switchyard\""),
            "flywheel",
            "back",
        )
        .unwrap();
        kept.set_routing(in_force(&file, &store).unwrap().park_routing())
            .unwrap();
        assert_eq!(kept.routing().alerts.host, "switchyard");
    }

    /// Values that are valid together stay so across a restart: a build on
    /// family-b is checked against the review lists stored with it, not the
    /// file's alone.
    #[test]
    fn at_start_values_valid_together_are_all_kept() {
        let (store, _) = store();
        let file = file(POOL);
        for key in ["models.review", "models.behaviour", "models.verify"] {
            set(&file, &store, key, Some("[\"claude-x\"]"), "flywheel", "w").unwrap();
        }
        set(
            &file,
            &store,
            "models.build",
            Some("[\"model-b\"]"),
            "flywheel",
            "w",
        )
        .unwrap();
        let config = at_start(&file, &store).unwrap();
        assert_eq!(config.models.build.get(Tier::Normal)[0].model, "model-b");
        assert_eq!(config.models.review.get(Tier::Normal)[0].model, "claude-x");
        assert!(
            store
                .setting_events()
                .unwrap()
                .iter()
                .all(|event| event.name != "setting.ignored")
        );
    }

    #[test]
    fn a_value_admin_set_locks_its_tier_keys_and_its_parent_key() {
        let (first, _) = store();
        let file = file(POOL);
        set(
            &file,
            &first,
            "models.build",
            Some("[\"model-a\"]"),
            ADMIN,
            "owner",
        )
        .unwrap();
        let why = refusal(set(
            &file,
            &first,
            "models.build.normal",
            Some("[\"model-a\"]"),
            "flywheel",
            "w",
        ));
        assert!(why.contains("admin"), "{why}");
        let (other, _) = store();
        set(
            &file,
            &other,
            "models.build.normal",
            Some("[\"model-a\"]"),
            ADMIN,
            "owner",
        )
        .unwrap();
        let why = refusal(set(
            &file,
            &other,
            "models.build",
            Some("[\"model-a\"]"),
            "flywheel",
            "w",
        ));
        assert!(why.contains("admin"), "{why}");
        refusal(set(&file, &other, "models.build", None, "flywheel", "w"));
    }

    /// The example file with a `[console]` table.
    const CONSOLE_TABLE: &str = "\n[console]\nlisten = \"127.0.0.1:7878\"\n";

    #[test]
    fn the_file_settings_hold_their_bounds_and_the_total_is_at_least_the_largest_file() {
        let bare = file("");
        let file = file(CONSOLE_TABLE);
        let cases: &[(&str, &[&str], &[&str])] = &[
            (
                "console.file_max_bytes",
                &["1024", "104857600"],
                &["1023", "104857601", "\"1024\""],
            ),
            (
                // At least the largest file, 10 MB by default; at most 10 GiB.
                "console.files_max_total_bytes",
                &["10000000", "10737418240"],
                &["9999999", "10737418241", "0"],
            ),
            (
                "console.file_kinds",
                &["[\"png\"]", "[\"text\", \"pdf\", \"markdown\"]"],
                &["[]", "[\"exe\"]", "[\"png\", \"png\"]", "\"png\"", "[3]"],
            ),
        ];
        for (key, taken, refused) in cases {
            for value in *taken {
                let (store, _) = store();
                set(&file, &store, key, Some(value), "flywheel", "w")
                    .unwrap_or_else(|error| panic!("{key} = {value}: {error}"));
            }
            for value in *refused {
                let (store, _) = store();
                let why = refusal(set(&file, &store, key, Some(value), "flywheel", "w"));
                assert!(why.contains(key), "{key} = {value}: {why}");
                assert!(store.settings().unwrap().is_empty());
            }
        }
        // The largest file may not pass the total in force, set or the file's.
        let (store, _) = store();
        set(
            &file,
            &store,
            "console.files_max_total_bytes",
            Some("20000000"),
            "flywheel",
            "w",
        )
        .unwrap();
        let why = refusal(set(
            &file,
            &store,
            "console.file_max_bytes",
            Some("30000000"),
            "flywheel",
            "w",
        ));
        assert!(why.contains("below console.file_max_bytes"), "{why}");
        set(
            &file,
            &store,
            "console.file_max_bytes",
            Some("20000000"),
            "flywheel",
            "w",
        )
        .unwrap();
        set(
            &file,
            &store,
            "console.file_kinds",
            Some("[\"text\", \"png\"]"),
            "flywheel",
            "w",
        )
        .unwrap();
        let limits = file_limits(&file, &store);
        assert_eq!(
            (limits.max_bytes, limits.max_total),
            (20_000_000, 20_000_000)
        );
        assert_eq!(
            limits.kinds,
            [crate::store::FileKind::Text, crate::store::FileKind::Png]
                .into_iter()
                .collect()
        );
        // Each is listed, with its value and the file's.
        let rows = view(&file, &store).unwrap();
        let shown = |key: &str| rows.iter().find(|row| row["key"] == key).unwrap().clone();
        assert_eq!(shown("console.file_kinds")["value"], "[\"text\", \"png\"]");
        assert_eq!(shown("console.file_max_bytes")["file"], "10000000");
        let api = operating(&file, &store).unwrap();
        let kinds = api
            .iter()
            .find(|row| row["key"] == "console.file_kinds")
            .unwrap();
        assert_eq!(kinds["value"], json!(["text", "png"]));
        assert_eq!(kinds["default"].as_array().unwrap().len(), 11);
        assert_eq!(kinds["set_by"], "flywheel");
        assert!(
            kinds["bound"]
                .as_str()
                .unwrap()
                .starts_with("one or more of png")
        );
        // No [console] table: no console to set, and none listed.
        let (fresh, _) = crate::store::testing::store();
        let why = refusal(set(
            &bare,
            &fresh,
            "console.file_max_bytes",
            Some("2048"),
            "flywheel",
            "w",
        ));
        assert!(why.contains("no [console] table"), "{why}");
        assert!(
            !Key::all(&bare)
                .iter()
                .any(|key| key.name.starts_with("console."))
        );
    }

    #[test]
    fn a_value_the_owner_set_is_held_from_a_role_and_shown_with_its_holder() {
        let (store, clock) = store();
        let file = file(CONSOLE_TABLE);
        let owner = crate::store::OWNER;
        set(
            &file,
            &store,
            "waits.ci_minutes",
            Some("90"),
            owner,
            "the runners are slow",
        )
        .unwrap();
        let at = store.now();
        clock.advance(std::time::Duration::from_secs(600));
        for value in [Some("30"), None] {
            let why = refusal(set(
                &file,
                &store,
                "waits.ci_minutes",
                value,
                "flywheel",
                "w",
            ));
            let when = crate::store::cards::when_words(at, store.now());
            assert!(why.contains(&format!("set by owner at {when}")), "{why}");
        }
        // `yard settings` names the holder.
        let rows = view(&file, &store).unwrap();
        let line = text(&rows, store.now());
        let line = line
            .lines()
            .find(|l| l.starts_with("waits.ci_minutes = 90"))
            .unwrap();
        assert!(
            line.contains("set by owner at ") && line.contains("the runners are slow"),
            "{line}"
        );
        // Admin and the owner may change it; cleared, a role may set it.
        set(&file, &store, "waits.ci_minutes", Some("60"), ADMIN, "w").unwrap();
        set(&file, &store, "waits.ci_minutes", Some("45"), owner, "w").unwrap();
        set(&file, &store, "waits.ci_minutes", None, owner, "back").unwrap();
        set(
            &file,
            &store,
            "waits.ci_minutes",
            Some("30"),
            "flywheel",
            "w",
        )
        .unwrap();
        assert_eq!(in_force(&file, &store).unwrap().waits.ci_minutes, 30);
        // The owner's hold covers the overlapping model keys, as admin's does.
        let file = file_with_pool();
        set(
            &file,
            &store,
            "models.review",
            Some("[\"claude-x\"]"),
            owner,
            "w",
        )
        .unwrap();
        let why = refusal(set(
            &file,
            &store,
            "models.review.deep",
            Some("[\"model-b\"]"),
            "flywheel",
            "w",
        ));
        assert!(
            why.contains("overlaps models.review, which was set by owner at"),
            "{why}"
        );
    }

    fn file_with_pool() -> Config {
        file(POOL)
    }

    #[test]
    fn chief_can_change_its_own_setting() {
        let (store, _) = store();
        let mut file = file("");
        file.roles
            .as_mut()
            .unwrap()
            .get_mut("flywheel")
            .unwrap()
            .chief = true;
        set(
            &file,
            &store,
            "waits.ci_minutes",
            Some("90"),
            "flywheel",
            "w",
        )
        .unwrap();
        set(
            &file,
            &store,
            "waits.ci_minutes",
            Some("30"),
            "flywheel",
            "w",
        )
        .unwrap();
    }

    #[test]
    fn chief_values_are_held_from_all_roles_and_preserve_events() {
        let (store, _) = store();
        let mut file = file("");
        file.roles
            .as_mut()
            .unwrap()
            .get_mut("flywheel")
            .unwrap()
            .chief = true;
        set(
            &file,
            &store,
            "waits.ci_minutes",
            Some("90"),
            "flywheel",
            "w",
        )
        .unwrap();
        let rows = store.settings().unwrap();
        let events = store.setting_events().unwrap();
        for value in [Some("30"), None] {
            let why = refusal(set(
                &file,
                &store,
                "waits.ci_minutes",
                value,
                "another-role",
                "w",
            ));
            assert!(why.contains("set by flywheel"), "{why}");
            assert_eq!(store.settings().unwrap(), rows);
            assert_eq!(store.setting_events().unwrap(), events);
        }
        set(
            &file,
            &store,
            "waits.ci_minutes",
            Some("30"),
            "flywheel",
            "w",
        )
        .unwrap();
        assert_eq!(store.settings().unwrap()[0].by, "flywheel");
        let rows = store.settings().unwrap();
        let events = store.setting_events().unwrap();
        for value in [Some("45"), None] {
            let why = refusal(set(
                &file,
                &store,
                "waits.ci_minutes",
                value,
                "another-role",
                "w",
            ));
            assert!(why.contains("set by flywheel"), "{why}");
            assert_eq!(store.settings().unwrap(), rows);
            assert_eq!(store.setting_events().unwrap(), events);
        }
        set(&file, &store, "waits.ci_minutes", None, "flywheel", "w").unwrap();
        assert!(store.settings().unwrap().is_empty());
        assert_eq!(store.setting_events().unwrap().len(), events.len() + 1);
        set(
            &file,
            &store,
            "waits.ci_minutes",
            Some("30"),
            "another-role",
            "w",
        )
        .unwrap();
    }

    #[test]
    fn chief_model_overlap_respects_each_holder() {
        let mut file = file_with_pool();
        file.roles
            .as_mut()
            .unwrap()
            .get_mut("flywheel")
            .unwrap()
            .chief = true;
        for holder in [ADMIN, crate::store::OWNER] {
            for (held, requested) in [
                ("models.review", "models.review"),
                ("models.review", "models.review.deep"),
                ("models.review.deep", "models.review"),
            ] {
                let (store, _) = store();
                set(&file, &store, held, Some("[\"claude-x\"]"), holder, "w").unwrap();
                for value in [Some("[\"model-b\"]"), None] {
                    let why = refusal(set(&file, &store, requested, value, "flywheel", "w"));
                    assert!(why.contains(&format!("set by {holder}")), "{why}");
                }
            }
            // A chief row sorted before the protected row must not mask it.
            let (store, _) = store();
            set(
                &file,
                &store,
                "models.review",
                Some("[\"claude-x\"]"),
                "flywheel",
                "w",
            )
            .unwrap();
            set(
                &file,
                &store,
                "models.review.deep",
                Some("[\"model-b\"]"),
                holder,
                "w",
            )
            .unwrap();
            let why = refusal(set(
                &file,
                &store,
                "models.review",
                Some("[\"model-b\"]"),
                "flywheel",
                "w",
            ));
            assert!(why.contains(&format!("set by {holder}")), "{why}");
        }
        for (held, requested) in [
            ("models.review", "models.review.deep"),
            ("models.review.deep", "models.review"),
        ] {
            let (store, _) = store();
            set(&file, &store, held, Some("[\"claude-x\"]"), "flywheel", "w").unwrap();
            set(
                &file,
                &store,
                requested,
                Some("[\"model-b\"]"),
                "flywheel",
                "w",
            )
            .unwrap();
        }
    }

    #[test]
    fn a_value_admin_set_is_refused_to_a_role() {
        let (store, _) = store();
        let file = file("");
        set(
            &file,
            &store,
            "waits.ci_minutes",
            Some("90"),
            ADMIN,
            "owner's call",
        )
        .unwrap();
        let why = refusal(set(
            &file,
            &store,
            "waits.ci_minutes",
            Some("30"),
            "flywheel",
            "w",
        ));
        assert!(why.contains("set by admin"), "{why}");
        refusal(set(
            &file,
            &store,
            "waits.ci_minutes",
            None,
            "flywheel",
            "w",
        ));
        set(&file, &store, "waits.ci_minutes", Some("30"), ADMIN, "w").unwrap();
        assert_eq!(in_force(&file, &store).unwrap().waits.ci_minutes, 30);
    }

    #[test]
    fn at_start_a_value_the_file_no_longer_allows_is_ignored_once() {
        let (store, _) = store();
        let before = file(POOL);
        set(
            &before,
            &store,
            "models.review",
            Some("[\"claude-x\"]"),
            "flywheel",
            "w",
        )
        .unwrap();
        set(
            &before,
            &store,
            "waits.ci_minutes",
            Some("90"),
            "flywheel",
            "w",
        )
        .unwrap();
        // The file drops the pool.
        let after = file("");
        let config = at_start(&after, &store).unwrap();
        assert_eq!(config.models.review, after.models.review);
        assert_eq!(config.waits.ci_minutes, 90);
        let ignored: Vec<_> = store
            .setting_events()
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "setting.ignored")
            .collect();
        assert_eq!(ignored.len(), 1);
        assert_eq!(ignored[0].payload["key"], "models.review");
        assert!(
            ignored[0].payload["reason"]
                .as_str()
                .unwrap()
                .contains("\"claude-x\" is not in the file")
        );
        // Not used, and shown so.
        assert_eq!(
            in_force(&after, &store).unwrap().models.review,
            after.models.review
        );
        let rows = view(&after, &store).unwrap();
        let row = rows
            .iter()
            .find(|row| row["key"] == "models.review")
            .unwrap();
        assert!(row["set"]["ignored"].is_string());
        assert!(
            text(&rows, store.now())
                .contains("models.review = [\"model-b\"]\tignored: [\"claude-x\"]")
        );
        // A second start appends nothing more; a file that allows it again
        // uses it again.
        at_start(&after, &store).unwrap();
        assert_eq!(store.setting_events().unwrap().len(), 3);
        let config = at_start(&before, &store).unwrap();
        assert_eq!(config.models.review.get(Tier::Normal)[0].model, "claude-x");
        assert_eq!(store.settings().unwrap()[0].ignored, None);
    }

    #[test]
    fn at_start_values_of_a_table_that_fail_together_are_ignored_together() {
        let (store, _) = store();
        let file = file(POOL);
        // Each loads alone; together the build is on review's family.
        set(
            &file,
            &store,
            "models.review",
            Some("[\"claude-x\"]"),
            "flywheel",
            "w",
        )
        .unwrap();
        let both = set(
            &file,
            &store,
            "models.build",
            Some("[\"model-b\"]"),
            "flywheel",
            "w",
        );
        assert!(both.is_err());
        store
            .set_setting(
                "models.build",
                Some("[\"model-b\"]"),
                "flywheel",
                "w",
                |_| Ok(()),
            )
            .unwrap();
        store
            .set_setting("models.review", None, "flywheel", "w", |_| Ok(()))
            .unwrap();
        store
            .set_setting(
                "models.review",
                Some("[\"model-a\"]"),
                "flywheel",
                "w",
                |_| Ok(()),
            )
            .unwrap();
        store
            .set_setting("waits.ci_minutes", Some("90"), "flywheel", "w", |_| Ok(()))
            .unwrap();
        let config = at_start(&file, &store).unwrap();
        assert_eq!(config.models, file.models);
        assert_eq!(config.waits.ci_minutes, 90);
        let ignored: Vec<String> = store
            .settings()
            .unwrap()
            .into_iter()
            .filter(|row| row.ignored.is_some())
            .map(|row| row.key)
            .collect();
        assert_eq!(ignored, ["models.build", "models.review"]);
    }

    const NO_CONTROL: [&str; 12] = [
        "share_milestones",
        "pr_title",
        "commit_message",
        "pull_requests.labels",
        "pull_requests.draft",
        "pull_requests.draft_checks",
        "split_lines",
        "merge_method",
        "close_issue",
        "file_flake_tickets",
        "alert_workflows",
        "deep_paths",
    ];

    /// The keys of settings.md's operating table, each of its rows' first
    /// cell, with `<step>` and `<name>` filled in from `file`.
    fn table_keys(file: &Config) -> BTreeSet<String> {
        let doc = include_str!("../docs/design/settings.md");
        let table = doc
            .split("Operating settings, the whole list:")
            .nth(1)
            .expect("the operating table");
        let rows = table
            .lines()
            .skip_while(|line| !line.starts_with('|'))
            .take_while(|line| line.starts_with('|'))
            .skip(2);
        let mut keys = BTreeSet::new();
        for row in rows {
            let cell = row.split('|').nth(1).unwrap_or_default();
            for key in cell.split('`').skip(1).step_by(2) {
                match key {
                    "models.<step>" => keys.extend(STEPS.map(|step| format!("models.{step}"))),
                    "roles.<name>.model" => {
                        keys.extend(
                            file.roles
                                .iter()
                                .flatten()
                                .map(|(role, _)| format!("roles.{role}.model")),
                        );
                    }
                    key if key.starts_with("repos.<name>.") => {
                        let field = key.strip_prefix("repos.<name>.").unwrap();
                        keys.extend(
                            file.repos
                                .keys()
                                .map(|repo| format!("repos.{repo}.{field}")),
                        );
                    }
                    key => {
                        keys.insert(key.to_string());
                    }
                }
            }
        }
        keys
    }

    /// Every key of settings.md's operating table has a row in the read with
    /// the control and the `min` and `max` of its bound; the read lists no
    /// key the table lacks, with or without a `[console]` table.
    #[test]
    fn every_operating_key_names_its_input_with_its_bound() {
        let model = "{ model = \"model-a\", family = \"family-a\", display = \"Model A\" }";
        let text = format!("{POOL}\n[roles.flywheel]\nmodel = {model}\n");
        let with = file(&format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n"));
        let without = file(&text);
        let int = |min: i64, max: Option<i64>, unit: &str| json!({"kind": "int", "min": min, "max": max, "unit": unit});
        let roles: Vec<&str> = with.role_names();
        let one_role = json!({"kind": "role", "choices": roles});
        let many_roles = json!({"kind": "role", "choices": roles, "many": true});
        let mut want: Vec<(&str, Value)> = vec![
            ("jobs.job_timeout_secs", int(60, Some(86_400), "seconds")),
            ("jobs.check_timeout_secs", int(60, Some(86_400), "seconds")),
            ("waits.alert_after_minutes", int(1, None, "minutes")),
            ("waits.ci_minutes", int(1, None, "minutes")),
            ("parks.absent_minutes", int(1, None, "minutes")),
            ("service.host_alert_secs", int(1, None, "seconds")),
            (
                "service.lane_wait_move_secs",
                json!({"kind": "int", "min": 300, "max": 86_400, "unit": "seconds", "off": true}),
            ),
            ("limits.pass_errors", int(1, Some(20), "count")),
            ("limits.no_progress", int(2, Some(20), "count")),
            ("limits.merge_refusals", int(1, Some(50), "count")),
            ("limits.spend_factor", int(1, Some(20), "count")),
            ("limits.saved_work_days", int(1, None, "days")),
            ("limits.git_timeout_secs", int(30, Some(7200), "seconds")),
            ("limits.github_timeout_secs", int(5, Some(300), "seconds")),
            ("console.stuck_minutes", int(5, None, "minutes")),
            ("console.silent_minutes", int(10, Some(1440), "minutes")),
            ("console.yardd_replies_to", one_role),
            ("console.workflow_diff_max_lines", int(20, None, "count")),
            ("alerts.owner_after_minutes", int(1, None, "minutes")),
            ("alerts.present_minutes", int(1, None, "minutes")),
            ("merge_lock_lease_secs", int(60, Some(600), "seconds")),
            ("store.wait_days", int(1, Some(90), "days")),
            ("store.github_call_days", int(1, None, "days")),
            ("dispatch_stop_after", int(2, Some(50), "count")),
            (
                "console.file_max_bytes",
                json!({"kind": "bytes", "min": KIB, "max": 100 * MIB}),
            ),
            (
                "console.files_max_total_bytes",
                json!({"kind": "bytes", "min": with.file_limits().max_bytes, "max": 10 * GIB}),
            ),
        ];
        for alert in [
            "alerts.host",
            "alerts.github_repo",
            "alerts.ci_queued",
            "alerts.activation_failed",
            "alerts.token_cap",
            "alerts.yardd",
        ] {
            want.push((alert, many_roles.clone()));
        }
        let repos: Vec<String> = with
            .repos
            .keys()
            .map(|repo| format!("repos.{repo}.ci_start_minutes"))
            .collect();
        assert!(!repos.is_empty());
        for name in &repos {
            want.push((name, int(1, None, "minutes")));
        }
        let fixes: Vec<String> = with
            .repos
            .keys()
            .map(|repo| format!("repos.{repo}.fix_cancel_after_secs"))
            .collect();
        for name in &fixes {
            want.push((name, int(1, None, "seconds")));
        }
        let shares: Vec<String> = with
            .repos
            .keys()
            .map(|repo| format!("repos.{repo}.share_percent"))
            .collect();
        for name in &shares {
            want.push((name, int(0, Some(90), "percent")));
        }
        let waits: Vec<String> = with
            .repos
            .keys()
            .map(|repo| format!("repos.{repo}.overlap_wait_minutes"))
            .collect();
        for name in &waits {
            want.push((name, int(0, None, "minutes")));
        }
        let groups: Vec<String> = with
            .repos
            .keys()
            .map(|repo| format!("repos.{repo}.failure_group_hours"))
            .collect();
        for name in &groups {
            want.push((name, int(0, None, "hours")));
        }
        // A list of milestone names and a subject template have no control:
        // `yard set` changes them.
        let names: Vec<String> = with
            .repos
            .keys()
            .flat_map(|repo| NO_CONTROL.map(|field| format!("repos.{repo}.{field}")))
            .collect();
        for name in &names {
            want.push((name, Value::Null));
        }
        let kinds = "console.file_kinds";

        for file in [&with, &without] {
            let (store, _) = store();
            let rows = operating(file, &store).unwrap();
            let input = |name: &str| {
                rows.iter()
                    .find(|row| row["key"] == name)
                    .unwrap_or_else(|| panic!("{name} is not in the read"))["input"]
                    .clone()
            };
            // The table's keys, each with its input.
            let table = table_keys(file);
            for name in table.iter().filter(|name| !names.contains(name)) {
                assert!(input(name)["kind"].is_string(), "{name}");
            }
            for (name, expected) in &want {
                assert!(
                    table.contains(*name),
                    "{name} is not in settings.md's table"
                );
                assert_eq!(input(name), *expected, "{name}");
            }
            // Every other key of the table is a model list, a role's model or
            // the file kinds.
            for name in &table {
                if want.iter().all(|(key, _)| key != name) {
                    let kind = input(name)["kind"].clone();
                    let expected = match name.as_str() {
                        key if key == kinds => "kinds",
                        key if key.starts_with("roles.") => "model",
                        key if key.starts_with("models.") => "models",
                        key => panic!("{key} has no expected input"),
                    };
                    assert_eq!(kind, expected, "{name}");
                }
            }
            // And the read lists nothing the table lacks.
            for row in &rows {
                let name = row["key"].as_str().unwrap();
                assert!(
                    table.contains(name) || name.starts_with("models."),
                    "{name} is read but not in settings.md's table"
                );
                let has_input =
                    row["input"]["kind"].is_string() || name.ends_with(".share_milestones");
                assert!(has_input || names.iter().any(|n| n == name), "{name}");
            }
        }
        let file = &with;
        let kinds = Key::of(file, kinds).unwrap().input(file, file);
        assert_eq!(kinds["choices"].as_array().unwrap().len(), 11);
        // The pool first, then each other name the lists give, each once,
        // with its display name or else its name.
        let choices = Key::of(file, "models.fix").unwrap().input(file, file);
        assert_eq!(choices["kind"], "models");
        let names: Vec<&str> = choices["choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|choice| choice["name"].as_str().unwrap())
            .collect();
        assert_eq!(names[..3], ["model-b", "claude-x", "model-a"]);
        assert!(names.contains(&"model-a-large"), "{names:?}");
        let mut seen = BTreeSet::new();
        assert!(names.iter().all(|name| seen.insert(*name)), "{names:?}");
        assert_eq!(
            choices["choices"][1],
            json!({"name": "claude-x", "display": "claude-x", "family": "family-c"})
        );
        let model = Key::of(file, "roles.flywheel.model")
            .unwrap()
            .input(file, file);
        assert_eq!(model["kind"], "model");
        assert_eq!(model["choices"], choices["choices"]);
        // Every key the read lists has one.
        // A list of milestone names and a subject template have no control:
        // `yard set` changes them.
        let no_control = NO_CONTROL;
        for key in Key::all(file) {
            let input = key.input(file, file);
            let has_input = input["kind"].is_string()
                || no_control.iter().any(|field| key.name.ends_with(field));
            assert!(
                has_input || names.contains(&key.name.as_str()),
                "{}: {input}",
                key.name
            );
        }
    }

    /// The total's least follows the largest file in force, so the control
    /// never offers a total the set refuses.
    #[test]
    fn the_total_files_input_starts_at_the_largest_file_in_force() {
        let (store, _) = store();
        let file = file("\n[console]\nlisten = \"127.0.0.1:7878\"\n");
        set(
            &file,
            &store,
            "console.file_max_bytes",
            Some("50000000"),
            ADMIN,
            "w",
        )
        .unwrap();
        let rows = operating(&file, &store).unwrap();
        let total = rows
            .iter()
            .find(|row| row["key"] == "console.files_max_total_bytes")
            .unwrap();
        assert_eq!(total["input"]["min"], 50_000_000);
        let no_control = NO_CONTROL;
        assert!(rows.iter().all(|row| {
            let key = row["key"].as_str().unwrap();
            row["input"]["kind"].is_string() || no_control.iter().any(|end| key.ends_with(end))
        }));
    }

    /// The nine keys settings.md lists that `yard set` did not take: each
    /// holds its bound at both edges, is refused one past, shows the value
    /// in force, and shows its default when the file has no `[console]`.
    #[test]
    fn the_keys_settings_md_lists_are_set_within_their_bounds_and_shown() {
        let file = file(CONSOLE_TABLE);
        let cases: &[(&str, &[&str], &[&str], &str)] = &[
            (
                "limits.saved_work_days",
                &["1", "30", "3650"],
                &["0", "-1", "\"30\""],
                "30",
            ),
            (
                "limits.git_timeout_secs",
                &["30", "7200"],
                &["29", "7201"],
                "600",
            ),
            (
                "limits.github_timeout_secs",
                &["5", "300"],
                &["4", "301"],
                "30",
            ),
            (
                "console.silent_minutes",
                &["10", "1440"],
                &["9", "1441"],
                "120",
            ),
            (
                "console.workflow_diff_max_lines",
                &["20", "5000"],
                &["19", "0"],
                "200",
            ),
            (
                "merge_lock_lease_secs",
                &["60", "600"],
                &["59", "601"],
                "60",
            ),
            (
                "service.lane_wait_move_secs",
                &["0", "300", "86400"],
                &["1", "299", "86401", "-1"],
                "1800",
            ),
            (
                "console.yardd_replies_to",
                &["\"flywheel\"", "\"surveyor\""],
                &["\"nobody\"", "[\"flywheel\"]", "3"],
                // The role `[tickets] unknown_filer` names.
                "\"surveyor\"",
            ),
        ];
        for (key, taken, refused, default) in cases {
            let (first, _) = store();
            let config = in_force(&file, &first).unwrap();
            let shown_key = Key::of(&file, key).unwrap();
            assert_eq!(shown(&config, &shown_key), *default, "{key}");
            for value in *taken {
                let (store, _) = store();
                set(&file, &store, key, Some(value), ADMIN, "w")
                    .unwrap_or_else(|error| panic!("{key} = {value}: {error}"));
                let config = in_force(&file, &store).unwrap();
                assert_eq!(shown(&config, &shown_key), *value, "{key}");
            }
            for value in *refused {
                let (store, _) = store();
                let why = refusal(set(&file, &store, key, Some(value), ADMIN, "w"));
                assert!(why.contains(key), "{key} = {value}: {why}");
                assert!(store.settings().unwrap().is_empty());
            }
        }
        // The value in force is what the config holds, not only what is shown.
        let (forced, _) = store();
        for (key, value) in [
            ("limits.git_timeout_secs", "90"),
            ("limits.github_timeout_secs", "12"),
            ("limits.saved_work_days", "45"),
            ("console.silent_minutes", "240"),
            ("console.workflow_diff_max_lines", "80"),
            ("console.yardd_replies_to", "\"flywheel\""),
            ("merge_lock_lease_secs", "120"),
            ("service.lane_wait_move_secs", "0"),
        ] {
            set(&file, &forced, key, Some(value), ADMIN, "w").unwrap();
        }
        let now = in_force(&file, &forced).unwrap();
        assert_eq!(now.limits.git_timeout_secs, 90);
        assert_eq!(now.limits.github_timeout_secs, 12);
        assert_eq!(now.limits.saved_work_days, 45);
        assert_eq!(now.silent_minutes(), 240);
        assert_eq!(
            now.console.as_ref().map(|c| c.workflow_diff_max_lines),
            Some(80)
        );
        assert_eq!(
            now.console
                .as_ref()
                .and_then(|c| c.yardd_replies_to.as_deref()),
            Some("flywheel")
        );
        assert_eq!(now.merge_lock_lease_secs, 120);
        assert_eq!(now.service.lane_wait_move_secs, 0);
        // A bound the file's own value must hold at load, as a set one does.
        let text = |extra: &str| crate::config::testing::full("yard.db") + extra;
        for bad in [
            "\n[service]\nlane_wait_move_secs = 299\n",
            "\n[limits]\ngit_timeout_secs = 29\n",
            "\n[limits]\ngithub_timeout_secs = 301\n",
        ] {
            assert!(
                Config::parse(&text(bad), Path::new("/srv/yard")).is_err(),
                "{bad}"
            );
        }
        // With no `[console]` table the console keys show their defaults and
        // are not set.
        let bare = self::file("");
        let (bare_store, _) = store();
        let rows = operating(&bare, &bare_store).unwrap();
        for (key, _, _, default) in cases.iter().filter(|case| case.0.starts_with("console.")) {
            let row = rows.iter().find(|row| row["key"] == *key).unwrap();
            assert_eq!(
                row["value"],
                serde_json::to_value(parse_value(default).unwrap()).unwrap(),
                "{key}"
            );
            assert!(row["input"]["kind"].is_string(), "{key}");
            let why = refusal(set(&bare, &bare_store, key, Some(default), ADMIN, "w"));
            assert!(why.contains("no [console] table"), "{key}: {why}");
        }
    }

    /// A file's per-file maximum is at most the total in force, so the control
    /// never offers a size the set refuses (a 1 MiB total, 2 MiB file).
    #[test]
    fn the_file_max_input_stops_at_the_total_in_force() {
        let (store, _) = store();
        let file = file(CONSOLE_TABLE);
        let max_of = |store: &Store| {
            let rows = operating(&file, store).unwrap();
            let row = rows
                .iter()
                .find(|row| row["key"] == "console.file_max_bytes")
                .unwrap();
            (row["input"]["min"].clone(), row["input"]["max"].clone())
        };
        assert_eq!(max_of(&store), (json!(KIB), json!(100 * MIB)));
        set(
            &file,
            &store,
            "console.file_max_bytes",
            Some("1048576"),
            ADMIN,
            "w",
        )
        .unwrap();
        set(
            &file,
            &store,
            "console.files_max_total_bytes",
            Some("1048576"),
            ADMIN,
            "w",
        )
        .unwrap();
        assert_eq!(max_of(&store), (json!(KIB), json!(MIB)));
        // The offered edge is taken; one past it is what the old input offered.
        set(
            &file,
            &store,
            "console.file_max_bytes",
            Some("1048576"),
            ADMIN,
            "w",
        )
        .unwrap();
        let why = refusal(set(
            &file,
            &store,
            "console.file_max_bytes",
            Some("2097152"),
            ADMIN,
            "w",
        ));
        assert!(why.contains("console.files_max_total_bytes"), "{why}");
        // A total above 100 MiB leaves the 100 MiB cap.
        set(
            &file,
            &store,
            "console.files_max_total_bytes",
            Some("1073741824"),
            ADMIN,
            "w",
        )
        .unwrap();
        assert_eq!(max_of(&store), (json!(KIB), json!(100 * MIB)));
    }

    /// The `family` an input gives, held as the app holds it.
    fn family_allows(rule: &Value, list: &[String]) -> bool {
        let families = |value: &Value| -> Vec<String> {
            value
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f.as_str().unwrap().to_string())
                .collect()
        };
        let mut authors = families(&rule["authors"]);
        match rule["as"].as_str().unwrap() {
            "author" => {
                authors.extend(list.iter().cloned());
                rule["reviews"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|review| families(review).iter().any(|f| !authors.contains(f)))
            }
            _ => list.iter().any(|f| !authors.contains(f)),
        }
    }

    /// A list whose families the input's `family` allows is accepted, and one
    /// it does not is refused by the set, for every author and reviewer key.
    #[test]
    fn the_family_an_input_gives_agrees_with_what_the_set_accepts() {
        let file = file(POOL);
        let (first, _) = store();
        let config = in_force(&file, &first).unwrap();
        let family_of = |name: &str| {
            pool(&file)
                .into_iter()
                .find(|entry| entry.model == name)
                .unwrap()
                .family
        };
        let lists: &[&[&str]] = &[
            &["model-a"],
            &["model-b"],
            &["claude-x"],
            &["model-a", "model-b"],
            &["model-b", "claude-x"],
            &["model-a", "claude-x"],
        ];
        let mut refused = 0;
        for step in ["build", "fix", "review", "behaviour", "verify"] {
            for tier in [None, Some("small"), Some("deep")] {
                let key = match tier {
                    Some(tier) => format!("models.{step}.{tier}"),
                    None => format!("models.{step}"),
                };
                let input = Key::of(&file, &key).unwrap().input(&file, &config);
                let rule = &input["family"];
                assert!(rule.is_object(), "{key}: {input}");
                for list in lists {
                    let families: Vec<String> = list.iter().map(|name| family_of(name)).collect();
                    let text = format!(
                        "[{}]",
                        list.iter()
                            .map(|name| format!("\"{name}\""))
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    let (store, _) = store();
                    let result = set(&file, &store, &key, Some(&text), "flywheel", "w");
                    let allowed = family_allows(rule, &families);
                    assert_eq!(
                        result.is_ok(),
                        allowed,
                        "{key} = {text}: allowed {allowed}, set {result:?}; rule {rule}"
                    );
                    refused += usize::from(!allowed);
                }
            }
        }
        assert!(refused > 10, "the lists exercise the rule: {refused}");
        // A step the rule does not name, and a role's model, carry none.
        for key in ["models.diagnose", "models.questions"] {
            let input = Key::of(&file, key).unwrap().input(&file, &config);
            assert!(input.get("family").is_none(), "{key}: {input}");
        }
    }

    /// Under `prefer_different` no list is barred by its family, so no
    /// input gives one, and the set accepts a list of the authors' alone.
    #[test]
    fn under_prefer_different_no_input_gives_a_family() {
        let text = crate::config::testing::full("yard.db").replacen(
            "\n[models]\n",
            "\n[models]\nreview_family = \"prefer_different\"\n",
            1,
        ) + POOL;
        let file = Config::parse(&text, Path::new("/srv/yard")).unwrap();
        assert_eq!(
            file.models.review_family,
            crate::config::ReviewFamily::PreferDifferent
        );
        let (first, _) = store();
        let config = in_force(&file, &first).unwrap();
        for key in ["models.build", "models.review", "models.verify.deep"] {
            let input = Key::of(&file, key).unwrap().input(&file, &config);
            assert!(input.get("family").is_none(), "{key}: {input}");
        }
        let (store, _) = store();
        let list = Some("[\"model-a\"]");
        set(&file, &store, "models.review", list, "flywheel", "w").unwrap();
    }

    /// `model`'s "None": `[]` takes the role's model away, and a clear puts
    /// the file's back.
    #[test]
    fn a_role_model_set_to_none_leaves_the_role_with_none() {
        let (store, _) = store();
        let file =
            file("\n[roles.flywheel]\nmodel = { model = \"model-a\", family = \"family-a\" }\n");
        set(
            &file,
            &store,
            "roles.flywheel.model",
            Some("[]"),
            ADMIN,
            "w",
        )
        .unwrap();
        let now = in_force(&file, &store).unwrap();
        assert_eq!(now.role("flywheel").model, None);
        let key = Key::of(&file, "roles.flywheel.model").unwrap();
        assert_eq!(shown(&now, &key), "none");
        // A step's list may not be empty.
        let why = refusal(set(&file, &store, "models.fix", Some("[]"), ADMIN, "w"));
        assert!(why.contains("is a list of model names"), "{why}");
        set(&file, &store, "roles.flywheel.model", None, ADMIN, "w").unwrap();
        let now = in_force(&file, &store).unwrap();
        assert_eq!(shown(&now, &key), "[\"model-a\"]");
    }
}
