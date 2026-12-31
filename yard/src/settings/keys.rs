//! Operating settings keys and their bounds (`docs/design/settings.md`).
//!
//! Holds: the settable key table, key parsing, validation and input bounds.
//! Edit it for: a key joining the list or a bound changing.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::config::{Config, Step};
use crate::types::Tier;

use super::{entry_of, entry_value, parse_value, pool, repo, step_of};

/// The steps of `[models]` a set list may replace.
pub(super) const STEPS: [&str; 7] = [
    "diagnose",
    "build",
    "review",
    "behaviour",
    "questions",
    "fix",
    "verify",
];

/// The keys that are numbers or role names, with their bounds.
const FIXED: [(&str, Bound); 28] = [
    ("started_limit", Bound::AtLeast(1)),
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
    ("service.pages", Bound::Switch),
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
pub(super) const KIB: i64 = 1024;
pub(super) const MIB: i64 = 1024 * KIB;
pub(super) const GIB: i64 = 1024 * MIB;

/// The `[console]` keys, set only when the file has a `[console]` table.
/// `files_max_total_bytes` is also at least `file_max_bytes` in force,
/// which the merged check holds ([`super::merged`]).
pub(super) const CONSOLE: [(&str, Bound); 7] = [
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
pub(super) const REPO_KEYS: [(&str, Bound); 19] = [
    ("open_pr_limit", Bound::AtLeast(1)),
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
    ("merge_skip_repeat", Bound::RepoValue),
    ("alert_workflows", Bound::RepoValue),
    ("deep_paths", Bound::Names),
];

/// The list of keys a refusal names.
pub(crate) const LIST: &str = "models.<step> and models.<step>.<small|normal|deep> (steps: diagnose, \
     build, review, behaviour, questions, fix, verify), roles.<name>.model, roles.<name>.skills, pipeline.<name>.<node>.skills, \
     jobs.job_timeout_secs, jobs.check_timeout_secs, waits.alert_after_minutes, \
     waits.ci_minutes, parks.absent_minutes, service.host_alert_secs, \
     service.lane_wait_move_secs, service.pages, repos.<name>.ci_start_minutes, repos.<name>.fix_cancel_after_secs, \
     repos.<name>.open_pr_limit, repos.<name>.share_milestones, repos.<name>.share_percent, repos.<name>.pr_title, \
     repos.<name>.commit_message, repos.<name>.overlap_wait_minutes, \
     repos.<name>.failure_group_hours, repos.<name>.pull_requests.labels, \
     repos.<name>.pull_requests.draft, repos.<name>.pull_requests.draft_checks, \
     repos.<name>.split_lines, repos.<name>.merge_method, repos.<name>.close_issue, \
     repos.<name>.file_flake_tickets, repos.<name>.merge_skip_repeat, repos.<name>.alert_workflows, repos.<name>.deep_paths, \
     alerts.host, alerts.github_repo, \
     alerts.ci_queued, alerts.activation_failed, alerts.token_cap, alerts.yardd, alerts.owner_after_minutes, \
     alerts.present_minutes, store.wait_days, store.github_call_days, limits.pass_errors, \
     limits.no_progress, limits.merge_refusals, limits.spend_factor, limits.saved_work_days, \
     limits.git_timeout_secs, limits.github_timeout_secs, merge_lock_lease_secs, \
     console.stuck_minutes, console.silent_minutes, \
     console.yardd_replies_to, console.workflow_diff_max_lines, console.file_max_bytes, console.files_max_total_bytes, console.file_kinds, \
     dispatch_stop_after, started_limit";

/// What a set value may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Bound {
    /// A list of model names from the pool.
    Models,
    /// A selection of skills in the last-read pack.
    Skills,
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
    /// true or false.
    Switch,
    /// Checked by config load, including nested workflow tables.
    RepoValue,
}

impl Bound {
    /// The bound in words, as the console's Settings rows show it.
    fn words(self) -> String {
        match self {
            Bound::Switch => "true or false".to_string(),
            Bound::RepoValue => "as config load checks it".to_string(),
            Bound::Models => "model names from the file's pool".to_string(),
            Bound::Skills => "skill names from the pack, each always or useful".to_string(),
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
pub(crate) struct Key {
    /// As typed: `models.fix`.
    pub(crate) name: String,
    /// Its path in the file.
    pub(super) path: Vec<String>,
    bound: Bound,
    /// For `models.<step>.<tier>`: the tier, set inside the step's tiers.
    pub(super) tier: Option<Tier>,
}

impl Key {
    /// `name` as an operating key of `file`; refused, naming the list, when
    /// it is not one.
    pub(crate) fn of(file: &Config, name: &str) -> Result<Key, String> {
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
        if let ["pipeline", pipeline, node, "skills"] =
            name.split('.').collect::<Vec<_>>().as_slice()
        {
            let selected = file
                .pipelines
                .get(pipeline)
                .and_then(|p| p.nodes.iter().find(|n| n.name == *node));
            if !selected.is_some_and(|n| {
                matches!(
                    n.kind,
                    crate::values::pipeline::NodeType::Job(_)
                        | crate::values::pipeline::NodeType::Review(_)
                )
            }) {
                return Err(format!("{name}: no such job or review node"));
            }
            if file.skills.is_none() {
                return Err(format!("{name}: no [skills] repo is configured"));
            }
            return Ok(key(
                vec!["pipeline", pipeline, node, "skills"],
                Bound::Skills,
                None,
            ));
        }
        if let Some(role) = name
            .strip_prefix("roles.")
            .and_then(|rest| rest.strip_suffix(".skills"))
        {
            if !file.roles.iter().flatten().any(|(named, _)| named == role) {
                return Err(format!("{name}: the file has no [roles.{role}] table"));
            }
            if file.skills.is_none() {
                return Err(format!("{name}: no [skills] repo is configured"));
            }
            return Ok(key(vec!["roles", role, "skills"], Bound::Skills, None));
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
    pub(crate) fn all(file: &Config) -> Vec<Key> {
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
        let roles = file.roles.iter().flatten().flat_map(|(role, _)| {
            [
                format!("roles.{role}.model"),
                format!("roles.{role}.skills"),
            ]
        });
        let pipelines = std::iter::once("default".to_string())
            .chain(
                file.pipelines
                    .pipelines
                    .keys()
                    .filter(|name| *name != "default")
                    .cloned(),
            )
            .flat_map(|name| {
                file.pipelines
                    .get(&name)
                    .into_iter()
                    .flat_map(move |pipeline| {
                        pipeline
                            .nodes
                            .iter()
                            .filter(|node| {
                                matches!(
                                    node.kind,
                                    crate::values::pipeline::NodeType::Job(_)
                                        | crate::values::pipeline::NodeType::Review(_)
                                )
                            })
                            .map({
                                let name = name.clone();
                                move |node| format!("pipeline.{name}.{}.skills", node.name)
                            })
                    })
            });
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
            .chain(pipelines)
            .chain(fixed)
            .chain(repos)
            .filter_map(|name| Key::of(file, &name).ok())
            .collect()
    }

    /// `text`, a TOML value, held to the key's bound: the value as it is
    /// put in the file, a model list with each name's whole entry.
    pub(super) fn value(&self, file: &Config, text: &str) -> Result<toml::Value, String> {
        let name = &self.name;
        let value = parse_value(text).map_err(|error| format!("{name}: {error}"))?;
        match self.bound {
            Bound::Skills => {
                let table = value.as_table().ok_or_else(|| {
                    format!("{name}: expected a table of skill names to always or useful")
                })?;
                if table
                    .values()
                    .any(|v| !matches!(v.as_str(), Some("always" | "useful")))
                {
                    return Err(format!("{name}: each skill must be always or useful"));
                }
                Ok(value)
            }
            Bound::RepoValue => Ok(value),
            Bound::Switch if value.is_bool() => Ok(value),
            Bound::Switch => Err(format!("{name} is true or false; {text} is not")),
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
    pub(crate) fn bound(&self) -> String {
        self.bound.words()
    }

    /// How the console edits the value (console-api.md, `GET /api/settings`,
    /// `input`): the control and the values it may reach, the same bound
    /// [`Key::value`] holds. `config` is the config in force, for the bound
    /// that follows another value (`console.files_max_total_bytes`).
    pub(crate) fn input(&self, file: &Config, config: &Config) -> Value {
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
            // Nor a template or a switch.
            Bound::Template | Bound::Switch | Bound::RepoValue | Bound::Skills => {
                return Value::Null;
            }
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

/// A `[console]` key read whether or not the file has the table, for the
/// console's defaults; `None` for any other name.
pub(super) fn console_key(name: &str) -> Option<Key> {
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
