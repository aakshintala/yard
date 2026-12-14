//! The config file: one TOML file naming the database, the repos yard serves,
//! the hosts and their caps, the GitHub Apps and the model per job kind.
//!
//! Unknown keys are an error, so a typo never silently falls back to a
//! default. A relative path is read against the config file's directory.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::ports::job_runner::JobKind;
use crate::types::Tier;

pub mod glob;
pub mod limits;
pub mod live;

pub use glob::Glob;
pub use limits::{DEFAULT_STUCK_MINUTES, Limits};
pub use live::Live;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The store's database file.
    pub database: PathBuf,
    /// How long a conductor's claim lasts without renewal. It is renewed at
    /// every step, so it must outlast the longest job.
    #[serde(default = "default_lease_secs")]
    pub lease_secs: u64,
    /// The claim's lease in place of `lease_secs`, which counts whole
    /// seconds. Not a key of the file: `None` but in tests, which shorten
    /// the lease to milliseconds.
    #[serde(skip)]
    pub lease_override: Option<Duration>,
    /// How long a repo's merge lock lasts without renewal (contracts.md,
    /// the merge step; t-473). Its holder renews it at a third of this, so
    /// a dead holder frees the repo within one lease. From 60 to 600: a merge
    /// request, bounded at 30 seconds, must end inside the lease left when
    /// the keeper first fails (`MIN_MERGE_LOCK_LEASE_SECS`).
    #[serde(default = "default_merge_lock_lease_secs")]
    pub merge_lock_lease_secs: u64,
    /// Jobs of one step in a row that fail on a host before any model
    /// turn, with the same error, before yardd stops dispatching that step
    /// there and alerts (models.md, amendment 2026-12-11). From 2 to 50.
    #[serde(default = "default_dispatch_stop_after")]
    pub dispatch_stop_after: u32,
    /// Root of the clones, one per repo at `<clones>/owner/name`, each with
    /// an `origin` remote.
    pub clones: PathBuf,
    /// Root of the lane worktrees, made at `<worktrees>/owner/name/t-<n>`.
    pub worktrees: PathBuf,
    /// The repos yard serves, by `owner/name`.
    pub repos: BTreeMap<String, Repo>,
    /// The hosts lanes run on, by name.
    pub hosts: BTreeMap<String, Host>,
    /// The `[hosts.<name>]` names in the order the file gives them: ties in
    /// placement go to the earlier.
    #[serde(skip)]
    pub host_order: Vec<String>,
    pub github: GitHub,
    pub jobs: Jobs,
    pub models: Models,
    /// The programs model jobs run in, by harness name
    /// (`docs/design/harness.md`, section 1). Every model of every list is
    /// served by exactly one.
    #[serde(default)]
    pub harness: BTreeMap<String, Harness>,
    pub service: Service,
    #[serde(default)]
    pub identity: Identity,
    #[serde(default)]
    pub client: Client,
    /// Optional: the console over HTTP. Absent, `yardd` opens no TCP port.
    #[serde(default)]
    pub console: Option<Console>,
    /// Optional: the tools' repo, whose versions each worker installs and
    /// each job is pinned to (`docs/design/worker.md`, section 9). Absent,
    /// jobs start unpinned.
    #[serde(default)]
    pub tools: Option<Tools>,
    /// How long a wait lasts before the owner hears of it.
    #[serde(default)]
    pub waits: Waits,
    /// `[owner]`: how long an owner answer recorded in session holds
    /// (`docs/design/identities.md`, section 4a), and how long, and how many,
    /// permission requests wait on the owner (`docs/design/harness.md`,
    /// Amendment 2026-12-05). Kept settings: read from this file only.
    #[serde(default)]
    pub owner: OwnerSettings,
    /// How long the store keeps what it records.
    #[serde(default)]
    pub store: StoreSettings,
    /// `[limits]`: what parks a ticket, and the spend brake's multiple.
    #[serde(default)]
    pub limits: Limits,
    /// What a job's output shows of a provider's limit, and how long a
    /// provider that refused a job stays out (`docs/design/models.md`,
    /// section 2).
    #[serde(default)]
    pub quota: Quota,
    /// When a park nobody acts on reaches the owner.
    #[serde(default)]
    pub parks: Parks,
    /// What the session log removes, cuts and keeps
    /// (`docs/design/harness.md`, section 3).
    #[serde(default)]
    pub session_log: SessionLog,
    /// Which role gets each alert a role acts on, and when the owner gets
    /// it instead (console-api.md Amendment 15).
    #[serde(default)]
    pub alerts: Alerts,
    /// Required, but read as absent here so the error names the key: an
    /// empty `unknown_filer` fails the load below.
    #[serde(default)]
    pub tickets: Tickets,
    /// Per-role settings, by role name. A role with no table takes the
    /// defaults. The roles are its keys and [`DEFAULT_ROLES`].
    #[serde(default)]
    pub roles: Option<BTreeMap<String, Role>>,
    /// The names of `[roles]` in the order the file gives them: the order
    /// a park looks for a grant holder in (`docs/design/parks.md`, section 2).
    #[serde(skip)]
    pub role_order: Vec<String>,
    /// `[roles] standup_chair` and `standup_wait_minutes`: the two keys of
    /// `[roles]` that are not a role's table (`docs/design/roles.md`,
    /// section 4, "The stand-up").
    #[serde(skip)]
    pub standup: Standup,
    /// `[pipeline.<name>]` and `[forms.<name>]`: read from the text by
    /// `conductor::pipeline_load` into `pipelines`, so taken here as is.
    #[serde(default, rename = "pipeline", deserialize_with = "taken")]
    pub pipeline_tables: (),
    #[serde(default, rename = "forms", deserialize_with = "taken")]
    pub forms_tables: (),
    /// The pipelines and forms config gives, checked by every load rule of
    /// `docs/design/pipeline.md`, section 1.
    #[serde(skip)]
    pub pipelines: crate::conductor::pipeline_load::Loaded,
    /// The absolute path this config was loaded from; none when parsed from
    /// text. A lane's credential helper is given it, so it finds this
    /// config from a check's clean environment.
    #[serde(skip)]
    pub source: Option<PathBuf>,
    /// The ticket and PR templates (descriptions.md, section 7), read by
    /// [`Config::load`]; the shipped ones when parsed from text.
    #[serde(skip)]
    pub templates: crate::templates::Templates,
    /// The file's text and the directory its relative paths are read
    /// against, as parsed: what a set value is applied to and checked with
    /// (`docs/design/settings.md`).
    /// One pointer, so a config held by value stays its old size.
    #[serde(skip)]
    pub file: std::sync::Arc<(String, PathBuf)>,
    /// The roles whose table is a file in [`ROLES_DIR`] beside the config
    /// file, each with that file (`docs/design/roles.md`, Amendment
    /// 2026-12-09). Empty when parsed from text.
    #[serde(skip)]
    pub role_files: BTreeMap<String, PathBuf>,
}

/// The directory beside the config file that holds one file per role's
/// table, `<name>.toml`, and its charter, `<name>.md`
/// (`docs/design/roles.md`, Amendment 2026-12-09).
pub const ROLES_DIR: &str = "roles.d";

/// The `.toml` files of `dir`, by role name in name order: none when `dir`
/// does not exist. Subdirectories (`removed/`) are not read.
fn role_files(dir: &Path) -> std::io::Result<BTreeMap<String, PathBuf>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(error),
    };
    let mut files = BTreeMap::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "toml")
            && path.is_file()
            && let Some(name) = path.file_stem().and_then(|stem| stem.to_str())
        {
            files.insert(name.to_string(), path.clone());
        }
    }
    Ok(files)
}

/// `value` as TOML writes it inline: a table as `{ k = v }`, so a nested
/// table stays on its key's line.
pub fn inline(value: &toml::Value) -> String {
    match value {
        toml::Value::String(text) => {
            let mut out = String::from("\"");
            for c in text.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\t' => out.push_str("\\t"),
                    '\r' => out.push_str("\\r"),
                    c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        toml::Value::Integer(n) => n.to_string(),
        toml::Value::Float(f) if f.is_nan() => "nan".to_string(),
        toml::Value::Float(f) if f.is_infinite() => {
            (if *f > 0.0 { "inf" } else { "-inf" }).to_string()
        }
        toml::Value::Float(f) => format!("{f:?}"),
        toml::Value::Boolean(b) => b.to_string(),
        toml::Value::Datetime(at) => at.to_string(),
        toml::Value::Array(items) => {
            let items: Vec<String> = items.iter().map(inline).collect();
            format!("[{}]", items.join(", "))
        }
        toml::Value::Table(table) => {
            let keys: Vec<String> = table
                .iter()
                .map(|(key, value)| format!("{} = {}", live::key_name(key), inline(value)))
                .collect();
            match keys.is_empty() {
                true => "{}".to_string(),
                false => format!("{{ {} }}", keys.join(", ")),
            }
        }
    }
}

/// The config file's `text` with each role file of `dir` after it as the
/// `[roles.<name>]` table it holds, and those files by role name. A file
/// that does not parse as one role's table fails here, naming it; a name
/// that is also a `[roles.<name>]` table of the config file at `path` fails,
/// naming both.
fn with_role_files(
    text: &str,
    path: &Path,
    dir: &Path,
) -> Result<(String, BTreeMap<String, PathBuf>), ConfigError> {
    let files = role_files(dir).map_err(|source| ConfigError::Read {
        path: dir.to_path_buf(),
        source,
    })?;
    // A config file that does not parse fails on its own text, with its line.
    let table = match text.parse::<toml::Table>() {
        Ok(table) if !files.is_empty() => table,
        _ => return Ok((text.to_string(), BTreeMap::new())),
    };
    let in_file = table.get("roles").and_then(toml::Value::as_table);
    let mut combined = text.to_string();
    for (name, file) in &files {
        let parse = |source: toml::de::Error| ConfigError::Parse {
            path: file.clone(),
            source: Box::new(source),
        };
        if in_file.is_some_and(|roles| roles.contains_key(name)) {
            return Err(ConfigError::Roles {
                path: path.to_path_buf(),
                message: format!(
                    "role {name} is in both {} ([roles.{name}]) and {}: keep one",
                    path.display(),
                    file.display()
                ),
            });
        }
        if STANDUP_KEYS.contains(&name.as_str()) {
            return Err(ConfigError::Roles {
                path: file.clone(),
                message: format!("{name} is a key of [roles], not a role's name"),
            });
        }
        let body = std::fs::read_to_string(file).map_err(|source| ConfigError::Read {
            path: file.clone(),
            source,
        })?;
        let role: toml::Table = body.parse().map_err(parse)?;
        // Read alone first, so a bad key is named in its own file.
        toml::Value::Table(role.clone())
            .try_into::<Role>()
            .map_err(parse)?;
        // One header, then each key with its value inline: a nested table
        // stays inside the role's.
        combined.push_str(&format!("\n[roles.{}]\n", live::key_name(name)));
        for (key, value) in &role {
            combined.push_str(&format!("{} = {}\n", live::key_name(key), inline(value)));
        }
    }
    Ok((combined, files))
}

/// A table another module reads from the config's text.
fn taken<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
    serde::de::IgnoredAny::deserialize(deserializer).map(|_| ())
}

/// `[tools]` (`docs/design/worker.md`, section 9).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tools {
    /// The tools' repo, `owner/name`: one of `[repos]`.
    pub repo: String,
    /// The roles a deploy's note and a `tools_failed` alert go to. Absent:
    /// every role.
    #[serde(default)]
    pub notify: Option<Vec<String>>,
    /// Strings no file under a version's `bin/` may hold: a worker refuses
    /// such a version.
    #[serde(default)]
    pub forbid: Vec<String>,
}

/// `[waits]` (`docs/design/parks.md`, section 1): when a wait that lasts
/// reaches the role that can act.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Waits {
    /// Minutes a wait condition is open before `yardd` alerts its role.
    #[serde(default = "default_alert_after_minutes")]
    pub alert_after_minutes: u32,
    /// Minutes a ticket waits on one head's checks before it holds
    /// `ci:<repo>`, and on a queued required job before it holds
    /// `ci-queued:<repo>`.
    #[serde(default = "default_ci_minutes")]
    pub ci_minutes: u32,
}

impl Default for Waits {
    fn default() -> Waits {
        Waits {
            alert_after_minutes: default_alert_after_minutes(),
            ci_minutes: default_ci_minutes(),
        }
    }
}

/// `[owner]`: what waits on the owner (`docs/design/harness.md`, Amendment
/// 2026-12-05).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerSettings {
    /// Seconds a permission request waits for the owner's answer before it
    /// expires. Not above any activation's timeout: the wait counts toward it.
    #[serde(default = "default_permission_wait_secs")]
    pub permission_wait_secs: u64,
    /// The most permission requests waiting at once, across every session.
    #[serde(default = "default_permission_open")]
    pub permission_open: u32,
    /// Days a topic's `once` record holds, and a pending record waits for
    /// the owner's confirmation, from when it was written: at least 1.
    #[serde(default = "default_once_days")]
    pub once_days: u32,
}

fn default_permission_wait_secs() -> u64 {
    600
}

fn default_permission_open() -> u32 {
    5
}

impl Default for OwnerSettings {
    fn default() -> OwnerSettings {
        OwnerSettings {
            permission_wait_secs: default_permission_wait_secs(),
            permission_open: default_permission_open(),
            once_days: default_once_days(),
        }
    }
}

/// `[session_log]` (`docs/design/harness.md`, section 3).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionLog {
    /// Days a run's events are kept. Its row stays after, with its counts;
    /// a run of a ticket is kept at least 30 days after the ticket closes.
    #[serde(default = "default_keep_days")]
    pub keep_days: u64,
    /// Regular expressions whose matches are removed from every event,
    /// beside the built-in shapes.
    #[serde(default)]
    pub remove: Vec<String>,
    /// A tool's input is cut at this many bytes.
    #[serde(default = "default_tool_input_max_bytes")]
    pub tool_input_max_bytes: usize,
    /// A tool's result is cut to this many lines (and 2,000 bytes).
    #[serde(default = "default_tool_result_max_lines")]
    pub tool_result_max_lines: usize,
}

fn default_keep_days() -> u64 {
    crate::session_log::KEEP_DAYS
}

fn default_tool_input_max_bytes() -> usize {
    crate::session_log::TOOL_INPUT_MAX_BYTES
}

fn default_tool_result_max_lines() -> usize {
    crate::session_log::TOOL_RESULT_MAX_LINES
}

impl Default for SessionLog {
    fn default() -> SessionLog {
        SessionLog {
            keep_days: default_keep_days(),
            remove: Vec::new(),
            tool_input_max_bytes: default_tool_input_max_bytes(),
            tool_result_max_lines: default_tool_result_max_lines(),
        }
    }
}

/// `[store]` (`docs/design/settings.md`): how long the store keeps what it
/// records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreSettings {
    /// Days a closed row of `ticket_waits`, `condition_spans` or
    /// `ticket_blocks` is kept:
    /// from 1 to 90, the longest window `GET /api/rounds` takes.
    #[serde(default = "default_wait_days")]
    pub wait_days: u32,
    /// Days a row of `github_calls` is kept: at least 1.
    #[serde(default = "default_github_call_days")]
    pub github_call_days: u32,
}

impl Default for StoreSettings {
    fn default() -> StoreSettings {
        StoreSettings {
            wait_days: default_wait_days(),
            github_call_days: default_github_call_days(),
        }
    }
}

fn default_once_days() -> u32 {
    crate::store::ONCE_DAYS
}

impl SessionLog {
    /// What a supervisor applies, as an order carries it.
    pub fn rules(&self) -> crate::session_log::LogRules {
        crate::session_log::LogRules {
            remove: self.remove.clone(),
            tool_input_max_bytes: self.tool_input_max_bytes,
            tool_result_max_lines: self.tool_result_max_lines,
        }
    }
}

fn default_wait_days() -> u32 {
    90
}

fn default_github_call_days() -> u32 {
    30
}

/// `[quota]` (`docs/design/models.md`, section 2): the limit messages a
/// failed job's output is matched against, and how long a provider whose
/// message gives no reset stays `depleted`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quota {
    /// Regular expressions tried for every provider. A capture group named
    /// `reset` holds the epoch time the limit resets, in seconds.
    #[serde(default)]
    pub limit_patterns: Vec<String>,
    /// Minutes a provider stays `depleted` when its message gives no reset.
    #[serde(default = "default_backoff_minutes")]
    pub backoff_minutes: u32,
    /// `[quota.providers.<name>]`, by provider name.
    #[serde(default)]
    pub providers: BTreeMap<String, QuotaProvider>,
    /// The quota feed's URL (section 2's "A feed" row): read in the
    /// background while a ticket is open. None reads only jobs.
    #[serde(default)]
    pub feed: Option<String>,
    /// Seconds between reads of the feed.
    #[serde(default = "default_refresh_secs")]
    pub refresh_secs: u64,
    /// Minutes a feed reading counts; an older one is `unknown`.
    #[serde(default = "default_max_age_minutes")]
    pub max_age_minutes: u32,
}

/// `[quota.providers.<name>]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaProvider {
    /// Regular expressions tried for this provider as well as `[quota]`'s.
    #[serde(default)]
    pub limit_patterns: Vec<String>,
    /// Percent left below which the provider's entries are skipped while
    /// the reading's `left` is known: a provider kept in reserve.
    #[serde(default)]
    pub min_left: Option<i64>,
}

impl Default for Quota {
    fn default() -> Quota {
        Quota {
            limit_patterns: Vec::new(),
            backoff_minutes: default_backoff_minutes(),
            providers: BTreeMap::new(),
            feed: None,
            refresh_secs: default_refresh_secs(),
            max_age_minutes: default_max_age_minutes(),
        }
    }
}

fn default_backoff_minutes() -> u32 {
    30
}

fn default_refresh_secs() -> u64 {
    60
}

fn default_max_age_minutes() -> u32 {
    30
}

impl Quota {
    /// Every pattern, each compiled once: a pattern that does not compile
    /// is named in the error, and fails config load.
    fn check(&self) -> Result<(), String> {
        if self.refresh_secs == 0 {
            return Err("[quota] refresh_secs must be at least 1".to_string());
        }
        let providers = self.providers.iter().flat_map(|(name, provider)| {
            let at = format!("[quota.providers.{name}]");
            provider.limit_patterns.iter().map(move |p| (at.clone(), p))
        });
        let all = self
            .limit_patterns
            .iter()
            .map(|p| ("[quota]".to_string(), p))
            .chain(providers);
        for (at, pattern) in all {
            regex::Regex::new(pattern)
                .map_err(|error| format!("{at} limit_patterns {pattern:?}: {error}"))?;
        }
        Ok(())
    }

    /// When the failed job's `output`, run on `provider`, shows that
    /// provider's limit: `Some` of the reset time, in epoch milliseconds,
    /// the first matching pattern captured as `reset` (epoch seconds), or
    /// `Some(None)` when it captured none. `None` when no pattern matches.
    pub fn limit(&self, provider: &str, output: &str) -> Option<Option<i64>> {
        let own = self
            .providers
            .get(provider)
            .map(|provider| provider.limit_patterns.as_slice())
            .unwrap_or_default();
        self.limit_patterns
            .iter()
            .chain(own)
            .filter_map(|pattern| regex::Regex::new(pattern).ok())
            .find_map(|pattern| {
                let found = pattern.captures(output)?;
                let reset = found
                    .name("reset")
                    .and_then(|reset| reset.as_str().trim().parse::<i64>().ok())
                    .map(|secs| secs.saturating_mul(1000));
                Some(reset)
            })
    }
}

fn default_alert_after_minutes() -> u32 {
    30
}

fn default_ci_minutes() -> u32 {
    60
}

/// `[parks]` (`docs/design/parks.md`, section 4): when a park nobody acts
/// on reaches the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parks {
    /// Hours a park waits with no action from its taker before the owner
    /// hears of it. At least 1.
    #[serde(default = "default_stale_hours")]
    pub stale_hours: u32,
    /// Minutes a park waits before the owner hears of it while its taker is
    /// not there: no running activation, and no `yard wait --for` open or
    /// returned in the last 60 seconds. At least 1.
    #[serde(default = "default_absent_minutes")]
    pub absent_minutes: u32,
}

impl Default for Parks {
    fn default() -> Parks {
        Parks {
            stale_hours: default_stale_hours(),
            absent_minutes: default_absent_minutes(),
        }
    }
}

fn default_stale_hours() -> u32 {
    4
}

fn default_absent_minutes() -> u32 {
    30
}

/// `[alerts]` (console-api.md Amendment 15): the role each of five alerts
/// from `yardd` goes to, and how long it may go unanswered by that role
/// before the owner gets it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alerts {
    /// A host is down, and its disk, memory and harness conditions.
    #[serde(default = "default_machines_role")]
    pub host: String,
    /// GitHub does not answer for a repo.
    #[serde(default = "default_machines_role")]
    pub github_repo: String,
    /// A required check has been queued too long.
    #[serde(default = "default_machines_role")]
    pub ci_queued: String,
    /// A role reached its day's token cap.
    #[serde(default = "default_pacing_role")]
    pub token_cap: String,
    /// An activation ended badly twice.
    #[serde(default = "default_machines_role")]
    pub activation_failed: String,
    /// Minutes an alert may go unanswered by its role before the owner gets
    /// it. At least 1.
    #[serde(default = "default_owner_after_minutes")]
    pub owner_after_minutes: u32,
}

impl Default for Alerts {
    fn default() -> Alerts {
        Alerts {
            host: default_machines_role(),
            github_repo: default_machines_role(),
            ci_queued: default_machines_role(),
            token_cap: default_pacing_role(),
            activation_failed: default_machines_role(),
            owner_after_minutes: default_owner_after_minutes(),
        }
    }
}

impl Alerts {
    /// Each role key with its name, as the settings name them.
    pub fn roles(&self) -> [(&'static str, &str); 5] {
        [
            ("host", &self.host),
            ("github_repo", &self.github_repo),
            ("ci_queued", &self.ci_queued),
            ("token_cap", &self.token_cap),
            ("activation_failed", &self.activation_failed),
        ]
    }
}

fn default_machines_role() -> String {
    "switchyard".to_string()
}

fn default_pacing_role() -> String {
    "flywheel".to_string()
}

fn default_owner_after_minutes() -> u32 {
    60
}

/// `[tickets]`: who hears of a ticket whose filer is not a role, and how
/// long a title may be.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tickets {
    /// The role sent the missing-part note of a ticket whose filer is not
    /// a configured role (`docs/design/descriptions.md`, section 3). No
    /// default: a role's name is config, and an empty one fails the load.
    #[serde(default)]
    pub unknown_filer: String,
    /// The longest title, in Unicode characters, that `yard ticket create`
    /// and `yard ticket edit --title` take and yardd files
    /// (`docs/design/descriptions.md`, section 7).
    #[serde(default = "default_title_max")]
    pub title_max: usize,
}

impl Default for Tickets {
    fn default() -> Tickets {
        Tickets {
            unknown_filer: String::new(),
            title_max: default_title_max(),
        }
    }
}

/// The default `[tickets] title_max`.
pub const DEFAULT_TITLE_MAX: usize = 80;

fn default_title_max() -> usize {
    DEFAULT_TITLE_MAX
}

/// One role's settings (`docs/design/roles.md`, section 1).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Role {
    /// The charter file, relative to the config file. Needed to build a
    /// brief; a role table from before briefs has none.
    #[serde(default)]
    pub charter: Option<PathBuf>,
    /// Config load fails when the charter is larger.
    #[serde(default = "default_charter_max_bytes")]
    pub charter_max_bytes: usize,
    /// Whether the table sets `effort`, a key it no longer has: the effort
    /// is the picked entry's, on the `model` step. Set, config load fails.
    #[serde(default, rename = "effort", deserialize_with = "present")]
    pub effort_set: bool,
    /// Open commitments the role may have at most.
    #[serde(default = "default_commitments_cap")]
    pub commitments_cap: u32,
    /// Budget for the rendered `always` lessons: adding one past it is
    /// refused.
    #[serde(default = "default_part_max_bytes")]
    pub lessons_always_max_bytes: usize,
    /// Budget for the rendered matched lessons: the rest are left out.
    #[serde(default = "default_part_max_bytes")]
    pub lessons_matched_max_bytes: usize,
    /// Budget for the rendered commitments, brief part 4.
    #[serde(default = "default_part_max_bytes")]
    pub commitments_max_bytes: usize,
    /// Budget for the subject, brief part 6.
    #[serde(default = "default_subject_max_bytes")]
    pub subject_max_bytes: usize,
    /// Budget for the decisions, brief part 7.
    #[serde(default = "default_decisions_max_bytes")]
    pub decisions_max_bytes: usize,
    /// Budget for the headlines of what the role's other sessions wrote
    /// (section 10, Headlines).
    #[serde(default = "default_headlines_max_bytes")]
    pub headlines_max_bytes: usize,
    /// Budget for the role's newest journal lines in a brief (section 10).
    #[serde(default = "default_journal_max_bytes")]
    pub journal_max_bytes: usize,
    /// Budget for the journal lines written on the brief's own session that
    /// the newest lines leave out (section 10).
    #[serde(default = "default_journal_session_max_bytes")]
    pub journal_session_max_bytes: usize,
    /// Budget for the factory's state, brief part 8.
    #[serde(default = "default_factory_max_bytes")]
    pub factory_max_bytes: usize,
    /// Hard cap on a brief: the part budgets must sum within it.
    #[serde(default = "default_brief_max_bytes")]
    pub brief_max_bytes: usize,
    /// Park reasons this role takes in place of the default taker
    /// (`docs/design/parks.md`, section 2). A reason may be on one role's
    /// list only.
    #[serde(default)]
    pub parks: Vec<String>,
    /// Grants the role holds beyond the shared set (identities.md section
    /// 1). For a built-in role they add to its column's defaults.
    #[serde(default)]
    pub may: Vec<Grant>,
    /// Defaults a built-in role gives up.
    #[serde(default)]
    pub may_not: Vec<Grant>,
    /// The models the role's session runs on (`docs/design/models.md`,
    /// section 1): a list, one table, or a table of the three tiers, as a
    /// `[models]` step. Absent, the role has none configured.
    #[serde(default)]
    pub model: Option<Step>,
    /// Whether `yardd` starts the role's activations (roles.md, section 3).
    /// A role with no `[roles.<name>]` table is a long session and starts
    /// none.
    #[serde(default = "default_activations")]
    pub activations: bool,
    /// The tokens the role's activations may spend in a day. A role's tag
    /// of an activating role without one is refused, and a role's post to
    /// one starts nothing, so two roles cannot start each other without a
    /// bound.
    #[serde(default)]
    pub max_tokens_per_day: Option<u64>,
    /// Triggers that start a `due` activation with no commitment
    /// (roles.md, section 3): a commitment trigger form, with `*` for any
    /// ticket, or `ticket:*:new`.
    #[serde(default)]
    pub wake_on: Vec<String>,
    /// The most of the role's activations that run at once (section 5).
    #[serde(default = "default_max_parallel")]
    pub max_parallel: u32,
    /// An activation still running after this long is stopped, end reason
    /// `timeout`.
    #[serde(default = "default_activation_max_minutes")]
    pub activation_max_minutes: u64,
    /// A live session attached to a topic with no heartbeat for this long
    /// is detached (section 8).
    #[serde(default = "default_attach_stale_secs")]
    pub attach_stale_secs: u64,
    /// The self-improvement run's period, in hours (section 4): a run is
    /// due at each hour since the epoch this divides. `0` turns it off.
    #[serde(default = "default_improve_every_hours")]
    pub improve_every_hours: u64,
    /// Hard cap on a self-improvement run's brief: its input budgets must
    /// sum within it.
    #[serde(default = "default_improve_brief_max_bytes")]
    pub improve_brief_max_bytes: usize,
    /// The context size at which the harness compacts a session (section
    /// 10), set on each activation job. Claude Code takes no less than
    /// [`MIN_COMPACT_WINDOW_TOKENS`], so config load refuses less.
    #[serde(default = "default_compact_window_tokens")]
    pub compact_window_tokens: u64,
    /// Whether the harness runs `yard activation compact-note` and
    /// `restore` at a compaction. Without them a session whose last turn
    /// read more than half the window is not resumed (section 10).
    #[serde(default = "default_activations")]
    pub compaction_hooks: bool,
    /// Budget for the subject's newest posts `yard activation restore`
    /// prints after the subject header.
    #[serde(default = "default_restore_posts_max_bytes")]
    pub restore_posts_max_bytes: usize,
}

/// The smallest `compact_window_tokens` Claude Code accepts.
pub const MIN_COMPACT_WINDOW_TOKENS: u64 = 100_000;

fn default_compact_window_tokens() -> u64 {
    150_000
}

fn default_restore_posts_max_bytes() -> usize {
    12_000
}

/// Any value: the key is there.
fn present<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    serde::de::IgnoredAny::deserialize(deserializer).map(|_| true)
}

fn default_activations() -> bool {
    true
}

fn default_max_parallel() -> u32 {
    2
}

fn default_activation_max_minutes() -> u64 {
    30
}

fn default_attach_stale_secs() -> u64 {
    crate::store::ATTACH_STALE_SECS
}

fn default_improve_every_hours() -> u64 {
    24
}

fn default_improve_brief_max_bytes() -> usize {
    147_456
}

impl Default for Role {
    fn default() -> Role {
        Role {
            charter: None,
            charter_max_bytes: default_charter_max_bytes(),
            effort_set: false,
            commitments_cap: default_commitments_cap(),
            lessons_always_max_bytes: default_part_max_bytes(),
            lessons_matched_max_bytes: default_part_max_bytes(),
            commitments_max_bytes: default_part_max_bytes(),
            subject_max_bytes: default_subject_max_bytes(),
            decisions_max_bytes: default_decisions_max_bytes(),
            headlines_max_bytes: default_headlines_max_bytes(),
            journal_max_bytes: default_journal_max_bytes(),
            journal_session_max_bytes: default_journal_session_max_bytes(),
            factory_max_bytes: default_factory_max_bytes(),
            brief_max_bytes: default_brief_max_bytes(),
            parks: Vec::new(),
            may: Vec::new(),
            may_not: Vec::new(),
            model: None,
            activations: default_activations(),
            max_tokens_per_day: None,
            wake_on: Vec::new(),
            max_parallel: default_max_parallel(),
            activation_max_minutes: default_activation_max_minutes(),
            attach_stale_secs: default_attach_stale_secs(),
            improve_every_hours: default_improve_every_hours(),
            improve_brief_max_bytes: default_improve_brief_max_bytes(),
            compact_window_tokens: default_compact_window_tokens(),
            compaction_hooks: default_activations(),
            restore_posts_max_bytes: default_restore_posts_max_bytes(),
        }
    }
}

/// A wider credential not every role holds (identities.md section 1).
/// Every other row of the table is every role's: since identities.md
/// ticket 17, `workflows` is the one grant, and any other name fails the
/// config load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Grant {
    /// A `gh-token` carrying `workflows` (section 5).
    Workflows,
}

/// The grants identities.md ticket 17 removed: their commands are every
/// role's now.
const REMOVED_GRANTS: [&str; 11] = [
    "close",
    "tier",
    "block",
    "run",
    "pause",
    "settle",
    "models",
    "cancel",
    "caps",
    "caps_lower",
    "cache",
];

impl<'de> Deserialize<'de> for Grant {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Grant, D::Error> {
        let name = String::deserialize(deserializer)?;
        match name.as_str() {
            "workflows" => Ok(Grant::Workflows),
            removed if REMOVED_GRANTS.contains(&removed) => Err(serde::de::Error::custom(format!(
                "grant `{removed}` is gone: every role holds every role command since \
                 identities.md ticket 17, and `workflows` is the one grant left"
            ))),
            other => Err(serde::de::Error::custom(format!(
                "unknown grant `{other}`: `workflows` is the one grant (identities.md ticket 17)"
            ))),
        }
    }
}

impl Grant {
    /// What a built-in role holds with no `may` line.
    pub fn defaults(role: &str) -> &'static [Grant] {
        match role {
            "switchyard" => &[Grant::Workflows],
            _ => &[],
        }
    }
}

/// The fixed budgets of brief parts 1 (`briefs/activation.md`) and 9 (the
/// ask), section 6. Part 1 rose from 6,000 when it gained the helper job
/// commands (harness.md H9), and to 6,600 for the `--seen` rule (t-364).
pub const PREAMBLE_MAX_BYTES: usize = 6600;
pub const ASK_MAX_BYTES: usize = 1000;
/// The heading and the blank lines a fixed text part wraps its text in
/// (`## Charter`, a blank line, the text, a blank line). A charter's budget
/// holds them, so config load counts them against `charter_max_bytes`.
pub const CHARTER_WRAP_BYTES: usize = "## Charter\n\n".len() + "\n\n".len();
/// The least budget a variable part may have: its heading, its empty text
/// and its "left out" lines fit in it, so rendering can hold any budget
/// config load accepts.
pub const MIN_PART_BYTES: usize = 512;

/// The least `subject_max_bytes` of the triage role: its subject holds
/// `briefs/triage.md` whole, the owner's note and every role's charter line
/// (console-api.md ticket 16).
pub const MIN_TRIAGE_SUBJECT_BYTES: usize = 8192;
/// The longest a role name or a repo's `owner/name` may be. A left-out line
/// names its role, or its repo, and must fit `MIN_PART_BYTES` with its
/// heading and the other lines of its part, so a longer name is refused at
/// load rather than cut out of a brief.
pub const MAX_NAME_BYTES: usize = 64;
pub const MAX_REPO_BYTES: usize = 140;

impl Role {
    /// Each part budget of a brief, by name, in brief order.
    pub fn part_budgets(&self) -> [(&'static str, usize); 12] {
        [
            ("briefs/activation.md", PREAMBLE_MAX_BYTES),
            ("charter_max_bytes", self.charter_max_bytes),
            ("lessons_always_max_bytes", self.lessons_always_max_bytes),
            ("commitments_max_bytes", self.commitments_max_bytes),
            ("lessons_matched_max_bytes", self.lessons_matched_max_bytes),
            ("subject_max_bytes", self.subject_max_bytes),
            ("decisions_max_bytes", self.decisions_max_bytes),
            ("headlines_max_bytes", self.headlines_max_bytes),
            ("journal_max_bytes", self.journal_max_bytes),
            ("journal_session_max_bytes", self.journal_session_max_bytes),
            ("factory_max_bytes", self.factory_max_bytes),
            ("the ask", ASK_MAX_BYTES),
        ]
    }

    /// Each input budget of a self-improvement run's brief, by name, in
    /// brief order (section 4).
    pub fn improve_budgets(&self) -> Vec<(&'static str, usize)> {
        crate::improve::INPUTS
            .iter()
            .map(|input| (input.name, input.budget.unwrap_or(self.charter_max_bytes)))
            .collect()
    }

    /// Why the role's budgets or charter do not hold, if they do not.
    fn check(&self, name: &str) -> Result<(), String> {
        if self.effort_set {
            return Err(format!(
                "[roles.{name}] effort is no longer a role key: put it on the entries of \
                 the role's model step, [roles.{name}] model = {{ model = ..., effort = ..., \
                 family = ... }} (docs/design/models.md, section 1)"
            ));
        }
        let variable = [
            ("lessons_always_max_bytes", self.lessons_always_max_bytes),
            ("commitments_max_bytes", self.commitments_max_bytes),
            ("lessons_matched_max_bytes", self.lessons_matched_max_bytes),
            ("subject_max_bytes", self.subject_max_bytes),
            ("decisions_max_bytes", self.decisions_max_bytes),
            ("headlines_max_bytes", self.headlines_max_bytes),
            ("journal_max_bytes", self.journal_max_bytes),
            ("journal_session_max_bytes", self.journal_session_max_bytes),
            ("factory_max_bytes", self.factory_max_bytes),
        ];
        if let Some((key, bytes)) = variable.iter().find(|(_, bytes)| *bytes < MIN_PART_BYTES) {
            return Err(format!(
                "[roles.{name}] {key} is {bytes}, less than the {MIN_PART_BYTES} bytes \
                 a part needs for its heading and its left-out lines"
            ));
        }
        let budgets = self.part_budgets();
        // Summed wide: two budgets near `usize::MAX` must refuse, not wrap.
        let sum: u128 = budgets.iter().map(|(_, bytes)| *bytes as u128).sum();
        if sum > self.brief_max_bytes as u128 {
            let listed = budgets
                .iter()
                .map(|(budget, bytes)| format!("{budget} {bytes}"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "[roles.{name}]: the brief's part budgets ({listed}) sum to {sum}, \
                 more than brief_max_bytes {}",
                self.brief_max_bytes
            ));
        }
        let improve = self.improve_budgets();
        let sum: u128 = improve.iter().map(|(_, bytes)| *bytes as u128).sum();
        if sum > self.improve_brief_max_bytes as u128 {
            let listed = improve
                .iter()
                .map(|(budget, bytes)| format!("{budget} {bytes}"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "[roles.{name}]: the improve brief's input budgets ({listed}) sum to {sum}, \
                 more than improve_brief_max_bytes {}",
                self.improve_brief_max_bytes
            ));
        }
        for written in &self.wake_on {
            crate::store::WakeOn::parse(written)
                .map_err(|error| format!("[roles.{name}] {error}"))?;
        }
        if self.max_parallel == 0 {
            return Err(format!(
                "[roles.{name}] max_parallel is 0: no activation could run"
            ));
        }
        if self.compact_window_tokens < MIN_COMPACT_WINDOW_TOKENS {
            return Err(format!(
                "[roles.{name}] compact_window_tokens is {}, less than the \
                 {MIN_COMPACT_WINDOW_TOKENS} Claude Code accepts",
                self.compact_window_tokens
            ));
        }
        if let Some(path) = &self.charter {
            let size = std::fs::metadata(path)
                .map_err(|error| format!("[roles.{name}] charter {}: {error}", path.display()))?
                .len();
            if size + CHARTER_WRAP_BYTES as u64 > self.charter_max_bytes as u64 {
                return Err(format!(
                    "[roles.{name}] charter {} is {size} bytes, and with the \
                     {CHARTER_WRAP_BYTES} bytes of its heading more than \
                     charter_max_bytes {}",
                    path.display(),
                    self.charter_max_bytes
                ));
            }
        }
        Ok(())
    }
}

fn default_part_max_bytes() -> usize {
    8000
}

fn default_charter_max_bytes() -> usize {
    12000
}

fn default_subject_max_bytes() -> usize {
    28000
}

fn default_decisions_max_bytes() -> usize {
    6000
}

fn default_factory_max_bytes() -> usize {
    4000
}

fn default_headlines_max_bytes() -> usize {
    3000
}

fn default_journal_max_bytes() -> usize {
    4000
}

fn default_journal_session_max_bytes() -> usize {
    2000
}

fn default_brief_max_bytes() -> usize {
    98304
}

fn default_commitments_cap() -> u32 {
    30
}

/// Who is asking: whether yardd enforces what an actor may do, and the
/// default lifetimes of the tokens it issues.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    #[serde(default)]
    pub enforce: Enforce,
    #[serde(default = "default_role_token_days")]
    pub role_token_days: u32,
    #[serde(default = "default_worker_token_days")]
    pub worker_token_days: u32,
}

impl Default for Identity {
    fn default() -> Identity {
        Identity {
            enforce: Enforce::default(),
            role_token_days: default_role_token_days(),
            worker_token_days: default_worker_token_days(),
        }
    }
}

/// How far yardd holds an actor to what it may do. `off`: every request
/// runs as before tokens. `warn`: the same, and a `--by` or `--holder` that
/// differs from the actor, and every request the table would refuse, is
/// logged. `on`: those are refused. `on` is a config error while yardd runs
/// jobs or checks as its own children, which makes them admin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Enforce {
    #[default]
    Off,
    Warn,
    On,
}

fn default_role_token_days() -> u32 {
    90
}

/// The shortest `[identity] worker_token_days` a config may set.
pub const MIN_WORKER_TOKEN_DAYS: u32 = 14;

fn default_worker_token_days() -> u32 {
    30
}

/// What the `yard` command sends with each request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Client {
    /// A file holding this caller's token, read when `YARD_TOKEN` is unset.
    #[serde(default)]
    pub token_file: Option<PathBuf>,
    /// Optional: the address of `yardd`'s network API, such as
    /// `https://box.example.ts.net`. Set, the CLI asks it instead of the
    /// socket; `YARD_URL` comes before it. `https`, or `http` to a loopback
    /// address only (see [`check_url`]).
    #[serde(default, deserialize_with = "client_url")]
    pub url: Option<String>,
}

fn client_url<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    use serde::de::Error;
    let url = String::deserialize(deserializer)?;
    check_url(&url).map_err(|message| D::Error::custom(format!("[client] url: {message}")))?;
    Ok(Some(url))
}

/// Whether the CLI may send a token to `url`: `https://<host>`, or
/// `http://` to a loopback address, where nothing on the network can read
/// the request. Anything else is refused before a token is sent.
pub fn check_url(url: &str) -> Result<(), String> {
    let (secure, rest) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
        (Some(rest), _) => (true, rest),
        (_, Some(rest)) => (false, rest),
        _ => return Err(format!("{url} is not an https or http URL")),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(format!("{url} names no host, or carries a user name"));
    }
    let host = match authority.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or(""),
        None => authority.split(':').next().unwrap_or(""),
    };
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    match secure || loopback {
        true => Ok(()),
        false => Err(format!(
            "{url} is plain http to a host that is not loopback; the token would cross the \
             network unencrypted: use https"
        )),
    }
}

/// The console `yardd` serves over HTTP.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Console {
    /// The address it listens on. Loopback only until the console has sign-in.
    #[serde(deserialize_with = "loopback")]
    pub listen: std::net::SocketAddr,
    /// Optional: the origin a proxy serves the console under, such as
    /// `https://box.example.ts.net`. Its host is accepted in `Host`, and it
    /// in `Origin`, beside the listen address and `localhost`.
    #[serde(default, deserialize_with = "origin")]
    pub origin: Option<String>,
    /// The WebAuthn relying party id of the owner's passkeys: the host of
    /// `origin`, or a parent domain of it. It needs `origin`, which must
    /// then be `https`, or `http` on `localhost`; `yardd` checks both at
    /// start. Absent, the console takes no writes.
    #[serde(default)]
    pub rp_id: Option<String>,
    /// Days a sign-in lasts before the owner signs in again.
    #[serde(default = "session_days")]
    pub session_days: u32,
    /// Days with no post after which `yardd` closes a topic the owner
    /// started, or its own alert to the owner, that holds no unanswered
    /// question. 0, the default, is off.
    #[serde(default = "idle_close_days")]
    pub idle_close_days: u32,
    /// Whether a keep-list answer, `pause`, `resume` and each action button
    /// need a fresh passkey assertion (identities.md section 4). Off, they
    /// run on the session and a one-use challenge.
    #[serde(default)]
    pub signed_writes: bool,
    /// The role that places the owner's new threads, and that opens
    /// streams and places threads beside the owner. Default `surveyor`.
    #[serde(default = "triage")]
    pub triage: String,
    /// The tokens a Summarise press takes from the day's cap, and the most
    /// its job may use before `yardd` stops it (console-api.md, Summarise).
    #[serde(default = "summary_reserve_tokens")]
    pub summary_reserve_tokens: u64,
    /// The tokens summary jobs started in one UTC day may be charged.
    #[serde(default = "max_summary_tokens_per_day")]
    pub max_summary_tokens_per_day: u64,
    /// The role that reads the owner's reply to a post from `yardd` when
    /// the thread's ticket has no open park taken by a role (console-api.md
    /// Amendment 14). Absent, the role `[tickets] unknown_filer` names.
    #[serde(default)]
    pub yardd_replies_to: Option<String>,
    /// Lines of a workflow file's diff a permissions question draws first;
    /// the rest opens in place. At least 20.
    #[serde(default = "workflow_diff_max_lines")]
    pub workflow_diff_max_lines: usize,
    /// Under this percent left, System names the subscription that runs out
    /// first (console-api.md Amendment 13). 1 to 100; default 20.
    #[serde(default = "quota_warn_pct")]
    pub quota_warn_pct: u32,
    /// Minutes a post a role owes on may wait before System calls the role
    /// silent (console-api.md Amendment 23, "A silent role"). 10 to 1440;
    /// default 120.
    #[serde(default = "silent_minutes")]
    pub silent_minutes: u32,
    /// Minutes a running job may run before System calls it stuck
    /// (`docs/design/settings.md`); at least 5.
    #[serde(default = "stuck_minutes")]
    pub stuck_minutes: u32,
    /// The command that starts `yardd`, which System shows while `yardd` is
    /// not answering (console-api.md Amendment 23). A kept setting; with
    /// none the page names no command.
    #[serde(default)]
    pub start_command: Option<String>,
    /// The largest file a post may carry, in bytes (console-api.md,
    /// Amendment 2026-12-06 (12)). Default 10 MB.
    #[serde(default = "file_max_bytes")]
    pub file_max_bytes: u64,
    /// The most `files/` may hold, in bytes. Default 5 GB.
    #[serde(default = "files_max_total_bytes")]
    pub files_max_total_bytes: u64,
    /// The kinds of file a post takes, by word: `png`, `jpeg`, `webp`,
    /// `gif`, `pdf`, `html`, `svg`, `markdown`, `csv`, `json`, `text`.
    /// Default all of them.
    #[serde(default = "file_kinds", deserialize_with = "file_kinds_of")]
    pub file_kinds: Vec<crate::store::FileKind>,
    /// The hosts a file shown in the viewer may load scripts, styles and
    /// fonts from, over https, matched exactly: each a bare host name
    /// ([`check_host_name`]). Default `cdnjs.cloudflare.com`.
    #[serde(default = "file_script_hosts", deserialize_with = "script_hosts")]
    pub file_script_hosts: Vec<String>,
    /// The time zone, an IANA name such as `Europe/Berlin`, that the times
    /// on a card from `yardd` are written in (console-api.md Amendment 14).
    /// Absent, the time zone of the host `yardd` runs on. `yardd` refuses to
    /// start on a name the system's zone database does not hold.
    #[serde(default)]
    pub time_zone: Option<String>,
    /// The app identifiers `GET /.well-known/apple-app-site-association`
    /// lists under `webcredentials`, so a device lets the Yard app use the
    /// console's passkey (app.md, Sign-in). Empty, that path is 404.
    #[serde(default)]
    pub app_ids: Vec<String>,
    /// The push services a notification subscription's endpoint may be on,
    /// each a bare host name matched exactly (console-api.md, Amendment
    /// 2026-12-05 (9)). Default Apple's, Google's and Mozilla's.
    #[serde(default = "push_hosts", deserialize_with = "push_hosts_of")]
    pub push_hosts: Vec<String>,
    /// The contact the push services are told for the sender: a `mailto:`
    /// address or an `https` URL. No default: setting it is the owner's
    /// step, and notifications cannot be turned on until it is set.
    #[serde(default, deserialize_with = "push_contact_of")]
    pub push_contact: Option<String>,
}

fn summary_reserve_tokens() -> u64 {
    20_000
}

fn max_summary_tokens_per_day() -> u64 {
    200_000
}

/// `[console] push_hosts` when none is given.
pub const DEFAULT_PUSH_HOSTS: &[&str] = &[
    "web.push.apple.com",
    "fcm.googleapis.com",
    "updates.push.services.mozilla.com",
];

fn push_hosts() -> Vec<String> {
    DEFAULT_PUSH_HOSTS
        .iter()
        .map(|host| host.to_string())
        .collect()
}

fn push_hosts_of<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    use serde::de::Error;
    let hosts = Vec::<String>::deserialize(deserializer)?;
    for host in &hosts {
        check_host_name(host).map_err(|why| {
            D::Error::custom(format!(
                "[console] push_hosts holds {host:?}, not a bare host name: {why}"
            ))
        })?;
    }
    Ok(hosts)
}

fn push_contact_of<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    use serde::de::Error;
    let contact = String::deserialize(deserializer)?;
    let well_formed = match contact.split_once(':') {
        Some(("mailto", rest)) => rest.contains('@') && !rest.contains(char::is_whitespace),
        Some(("https", rest)) => rest.starts_with("//") && !rest.contains(char::is_whitespace),
        _ => false,
    };
    if !well_formed {
        return Err(D::Error::custom(format!(
            "[console] push_contact is {contact:?}: give a mailto: address or an https URL"
        )));
    }
    Ok(Some(contact))
}

fn file_max_bytes() -> u64 {
    crate::store::FileLimits::default().max_bytes
}

fn files_max_total_bytes() -> u64 {
    crate::store::FileLimits::default().max_total
}

fn file_kinds() -> Vec<crate::store::FileKind> {
    crate::store::FileKind::ALL.to_vec()
}

/// `[console] file_script_hosts` when none is given.
pub const DEFAULT_FILE_SCRIPT_HOSTS: &[&str] = &["cdnjs.cloudflare.com"];

fn file_script_hosts() -> Vec<String> {
    DEFAULT_FILE_SCRIPT_HOSTS
        .iter()
        .map(|host| host.to_string())
        .collect()
}

fn file_kinds_of<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<crate::store::FileKind>, D::Error> {
    use serde::de::Error;
    Vec::<String>::deserialize(deserializer)?
        .iter()
        .map(|word| {
            crate::store::FileKind::from_word(word).ok_or_else(|| {
                D::Error::custom(format!(
                    "[console] file_kinds holds {word:?}, not a kind: the kinds are {}",
                    crate::store::FileKind::ALL
                        .map(|kind| kind.word())
                        .join(", ")
                ))
            })
        })
        .collect()
}

fn script_hosts<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    use serde::de::Error;
    let hosts = Vec::<String>::deserialize(deserializer)?;
    for host in &hosts {
        check_host_name(host).map_err(|why| {
            D::Error::custom(format!(
                "[console] file_script_hosts holds {host:?}, not a bare host name: {why}"
            ))
        })?;
    }
    Ok(hosts)
}

/// A bare host name (console-api.md, Amendment D-318-1, part 4): ASCII; two
/// or more labels joined by dots; each label 1 to 63 of `a-z`, `0-9` and
/// `-`, not starting or ending with `-`; at most 253 in all; the last label
/// not all digits. Else why not.
pub fn check_host_name(host: &str) -> Result<(), String> {
    if host.is_empty() {
        return Err("it is empty".into());
    }
    if host.len() > 253 {
        return Err("it is longer than 253 characters".into());
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return Err("it is a single label".into());
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return Err("each label is 1 to 63 characters".into());
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err("a label holds only a-z, 0-9 and -".into());
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err("a label neither starts nor ends with -".into());
        }
    }
    if labels[labels.len() - 1].bytes().all(|b| b.is_ascii_digit()) {
        return Err("its last label is all digits, as an address's is".into());
    }
    Ok(())
}

/// `[console] workflow_diff_max_lines` when none is given.
pub const DEFAULT_WORKFLOW_DIFF_MAX_LINES: usize = 200;

fn workflow_diff_max_lines() -> usize {
    DEFAULT_WORKFLOW_DIFF_MAX_LINES
}

/// `[console] quota_warn_pct` when none is given.
pub const DEFAULT_QUOTA_WARN_PCT: u32 = 20;

fn quota_warn_pct() -> u32 {
    DEFAULT_QUOTA_WARN_PCT
}

/// `[console] silent_minutes` when none is given.
pub const DEFAULT_SILENT_MINUTES: u32 = 120;

/// The bound on `[console] silent_minutes`.
pub const SILENT_MINUTES: std::ops::RangeInclusive<u32> = 10..=1440;

fn silent_minutes() -> u32 {
    DEFAULT_SILENT_MINUTES
}

fn stuck_minutes() -> u32 {
    DEFAULT_STUCK_MINUTES
}

/// `[console] triage` when none is given.
pub const DEFAULT_TRIAGE: &str = "surveyor";

fn triage() -> String {
    DEFAULT_TRIAGE.to_string()
}

/// Off: Done closes a thread, so nothing is closed for being idle
/// (console-api.md, Amendment 2026-12-06 (10)).
fn idle_close_days() -> u32 {
    0
}

fn session_days() -> u32 {
    7
}

/// An origin is a scheme, `http` or `https`, and a host with an optional
/// port: no path, query or user.
fn origin<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    use serde::de::Error;
    let text = String::deserialize(deserializer)?;
    match canonical_origin(&text) {
        Some(_) => Ok(Some(text)),
        None => Err(D::Error::custom(format!(
            "console origin {text:?} is not a scheme and host such as https://box.example.ts.net"
        ))),
    }
}

/// An origin as a browser writes it, and its `host[:port]` as a browser
/// sends it in `Host`: lower case, without the scheme's default port. `None`
/// when `text` is not `http` or `https`, a host name or bracketed IPv6
/// address, and an optional port from 1 to 65535.
pub fn canonical_origin(text: &str) -> Option<(String, String)> {
    let text = text.to_ascii_lowercase();
    let (scheme, authority) = text.split_once("://")?;
    let default = match scheme {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let (name, port) = match authority.strip_prefix('[') {
        Some(rest) => {
            // A browser writes an IPv6 address in its shortest form.
            let (ip, after) = rest.split_once(']')?;
            let ip: std::net::Ipv6Addr = ip.parse().ok()?;
            (format!("[{ip}]"), after)
        }
        None => {
            let at = authority.find(':').unwrap_or(authority.len());
            let name = &authority[..at];
            // Dot-separated labels of letters, digits and inner hyphens.
            let label = |label: &str| {
                (1..=63).contains(&label.len())
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            };
            if !name.split('.').all(label) {
                return None;
            }
            (name.to_string(), &authority[at..])
        }
    };
    let host = match port {
        "" => name,
        _ => match port.strip_prefix(':')?.parse::<u16>().ok()? {
            0 => return None,
            port if port == default => name,
            port => format!("{name}:{port}"),
        },
    };
    Some((format!("{scheme}://{host}"), host))
}

/// The console has no sign-in yet, so it must not be reachable off the host.
fn loopback<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<std::net::SocketAddr, D::Error> {
    use serde::de::Error;
    let addr = std::net::SocketAddr::deserialize(deserializer)?;
    match addr.ip().is_loopback() {
        true => Ok(addr),
        false => Err(D::Error::custom(format!(
            "console listen address {addr} is not a loopback address; \
             the console has no sign-in yet, so it listens on loopback only"
        ))),
    }
}

/// `yardd`: where it listens, the host it runs passes on, how often it
/// looks for work and where it keeps backups.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    /// The Unix socket `yardd` serves the CLI on.
    pub socket: PathBuf,
    /// The configured host `yardd` runs conductor passes on.
    pub host: String,
    /// How often the dispatcher looks for work, in seconds.
    #[serde(default = "default_tick_secs")]
    pub tick_secs: u64,
    /// How long after a pass ends in a wait, or an error, before it runs
    /// again, in seconds. A rate limit waits as long as GitHub asked.
    #[serde(default = "default_wait_secs")]
    pub wait_secs: u64,
    /// Where backups of the database are written.
    pub backup_dir: PathBuf,
    /// How often a backup is made, in seconds.
    #[serde(default = "default_backup_secs")]
    pub backup_secs: u64,
    /// How long after a failed backup the next is tried, in seconds.
    #[serde(default = "default_backup_retry_secs")]
    pub backup_retry_secs: u64,
    /// How many backups are kept; the oldest beyond this are deleted.
    #[serde(default = "default_backup_keep")]
    pub backup_keep: usize,
    /// Optional: the address `yardd` listens on for workers (`yard worker`).
    /// Absent, no listener runs and every host runs its jobs in `yardd`.
    #[serde(default)]
    pub worker_listen: Option<std::net::SocketAddr>,
    /// How long a worker's jobs may outlive its last heartbeat ack, in
    /// seconds: the lease `registered` gives it. At least 120, so a live
    /// connection, dropped after 45 s of silence, never outlasts it.
    #[serde(
        default = "default_worker_lease_secs",
        deserialize_with = "at_least_two_minutes"
    )]
    pub worker_lease_secs: u64,
    /// How long a host's worker may be gone before `yard status` shows the
    /// host as down and yardd logs an alert, in seconds.
    #[serde(default = "default_host_alert_secs")]
    pub host_alert_secs: u64,
    /// Optional: the group the socket is given, mode 0660, so its members
    /// reach it (identities.md section 3). Absent, the socket keeps
    /// `yardd`'s own group.
    #[serde(default)]
    pub socket_group: Option<String>,
}

fn default_worker_lease_secs() -> u64 {
    7200
}

fn default_host_alert_secs() -> u64 {
    3600
}

fn at_least_two_minutes<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u64, D::Error> {
    use serde::de::Error;
    match u64::deserialize(deserializer)? {
        secs if secs < 120 => Err(D::Error::custom(format!(
            "worker_lease_secs must be at least 120; it is {secs}"
        ))),
        secs => Ok(secs),
    }
}

fn default_tick_secs() -> u64 {
    30
}

fn default_wait_secs() -> u64 {
    60
}

fn default_backup_secs() -> u64 {
    60 * 60
}

fn default_backup_retry_secs() -> u64 {
    300
}

fn default_backup_keep() -> usize {
    24
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repo {
    /// The branch lanes merge in and PRs are opened against.
    pub base_branch: String,
    /// The bare local check, run as a shell command in the worktree.
    pub check: String,
    /// Optional: a shell command that runs the tests named in its arguments,
    /// as a failed check's failing tests run again on the base branch: the
    /// runner calls it as `sh -c '<check_tests> "$@"' sh <name>...`. Unset,
    /// a failed check gets no base run and names no test failing there.
    #[serde(default)]
    pub check_tests: Option<String>,
    /// Optional: a shell command that writes the repo's formatting, such as
    /// `cargo fmt`. A build or fix job runs it in its worktree as it ends,
    /// before its change is committed, so the change is committed formatted
    /// (pipeline.md section 1). A run that fails logs one line in the job's
    /// log and fails nothing. Unset: nothing runs.
    #[serde(default)]
    pub format: Option<String>,
    /// This repo's check timeout. Unset: `[jobs] check_timeout_secs`.
    #[serde(default)]
    pub check_timeout_secs: Option<u64>,
    /// The base run's own timeout. Unset: this repo's check timeout.
    #[serde(default)]
    pub base_timeout_secs: Option<u64>,
    /// Environment names this repo's check inherits besides the built-in
    /// list. Unset: `[jobs] check_env`.
    #[serde(default)]
    pub check_env: Option<Vec<String>>,
    /// A regex with one group, the test's name, matched against each line
    /// of a failed check's log, or a list of them, so one repo can read
    /// several runners: a line is read by the first that matches. Unset: the
    /// libtest line `test <name> ... FAILED`. Each is checked to compile,
    /// with a group, at load.
    #[serde(default)]
    pub failed_test_pattern: Option<crate::ports::github::TestPatterns>,
    /// Optional: a shell command run at the merge step, before the merge
    /// call, on the pushed head merged with the base branch as fetched then,
    /// as a check is: under a build slot, with `check_env` and the check
    /// timeout. A failure is a failed check on the merge with main
    /// (contracts.md). Unset, the merge step runs none.
    #[serde(default)]
    pub merge_check: Option<String>,
    /// Optional: the repo's migrations, `{ dir = "<path>", version =
    /// "YYYYMMDDHHMM" | "YYYYMMDDHHMMSS" | "number" }`. Set, a merge of main
    /// renumbers a migration the branch adds that takes a version main's
    /// newest has or sorts after (contracts.md, the merge step). Unset, none
    /// is renumbered.
    #[serde(default)]
    pub migrations: Option<crate::ports::git::Migrations>,
    /// A regex with one group, the test's name, matched against each line
    /// of a check's log once it is killed at its timeout: the tests still
    /// running then. Unset: libtest's
    /// `test <name> has been running for over 60 seconds`. Checked as
    /// `failed_test_pattern` is.
    #[serde(default)]
    pub running_test_pattern: Option<String>,
    /// The path, from the worktree root, of the JUnit XML file the check
    /// writes (cargo-nextest's, say). Set, the job runner reads a check
    /// run's failed and passed tests from it in place of
    /// `failed_test_pattern`; a run whose report is missing or does not
    /// parse names no test (repos.md section 2). Unset: the log is read.
    #[serde(default)]
    pub test_report: Option<String>,
    /// Path prefixes, relative to the repo root. A change to any file under
    /// one raises the ticket's review tier to deep.
    #[serde(default)]
    pub deep_paths: Vec<String>,
    /// Minutes a PR at the pushed head may wait with no check started on it
    /// before its ticket parks as `ci_missing`. At least 1.
    #[serde(
        default = "default_ci_start_minutes",
        deserialize_with = "at_least_one_minute"
    )]
    pub ci_start_minutes: u32,
    /// The checks every head gets, by check run name or status context. CI is
    /// green only once each has passed: one GitHub has not created yet is
    /// pending.
    #[serde(default)]
    pub required_checks: Vec<String>,
    /// The checks that decide whether main is red (repos.md section 4). While
    /// main is red, a pushed head whose failed checks all fail on main among
    /// these waits for main to be green instead of going to a fix round
    /// (order.md section 4). Empty: `required_checks`, and with both empty
    /// every failed check on main counts.
    #[serde(default)]
    pub main_checks: Vec<String>,
    /// Text to add to a park's `seen` when the park's text
    /// matches, in config order (move.md section 9).
    #[serde(default)]
    pub environment_hints: Vec<EnvironmentHint>,
    /// The repo docs a job's brief names (move.md section 9).
    #[serde(default)]
    pub docs: Docs,
    /// A resolution of a conflict with main that adds, or drops, more lines
    /// than this, conflict markers left out, resets the reviews
    /// (conductor-holes.md section 4). At least 1.
    #[serde(
        default = "default_merge_full_review_lines",
        deserialize_with = "at_least_one_line"
    )]
    pub merge_full_review_lines: u32,
    /// Files whose lines a resolution's counts leave out: lockfiles,
    /// snapshots, formatter output.
    #[serde(default)]
    pub merge_uncounted: Vec<Glob>,
    /// Files in which any line a resolution adds or drops resets the reviews.
    #[serde(default)]
    pub merge_always_full: Vec<Glob>,
    /// The issue labels a ticket carries (move.md section 2); `*` matches
    /// any run of characters.
    #[serde(default)]
    pub labels: Vec<Glob>,
    /// Labels a workflow of the repo reads. The import refuses to run when
    /// `labels` does not carry one.
    #[serde(default)]
    pub ci_labels: Vec<String>,
    /// While set, the import takes only issues carrying this label (move.md
    /// section 3, the fence).
    #[serde(default)]
    pub only_label: Option<String>,
    /// GitHub logins of the owner, the yard Apps and the roles. An imported
    /// ticket whose issue, ruling or plan comment was written by any other
    /// login is `outside` (identities.md section 3). Unset, every author is
    /// outside.
    #[serde(default)]
    pub team_logins: Vec<String>,
    /// GitHub logins whose comment on a ticket's issue is a sighting: it
    /// ends the ticket's `sighting` hold (move.md section 3).
    #[serde(default)]
    pub sighting_logins: Vec<String>,
    /// `quiet_close = { days, base_runs }` (move.md section 4a): a ticket
    /// whose `sighting` hold has lasted both closes with reason `quiet`.
    /// Absent: no quiet close.
    #[serde(default)]
    pub quiet_close: Option<QuietClose>,
    /// The repo's milestones in release order, read once, by the store's
    /// first open after the `milestones` migration, to rank them first
    /// (order.md section 3). After that the `milestones` table orders work
    /// and this key is not read: it is accepted so an older file still
    /// loads, and `yard doctor` says so.
    #[serde(default)]
    pub milestones: Vec<String>,
    /// `[repos.<repo>.import]`: how `yard import github` maps an issue.
    #[serde(default)]
    pub import: Import,
    /// `[repos.<repo>.export]`: the process label `yard export github` and
    /// `yard ticket return` put back for a ticket's state (move.md section 8).
    #[serde(default)]
    pub export: Export,
    /// `[repos.<repo>.release_hold]` (order.md, Amendment 2026-12-09): the
    /// workflow whose newest counting run, while red, holds the repo's
    /// merges. Absent: no release run holds anything, and none is read.
    #[serde(default)]
    pub release_hold: Option<ReleaseHold>,
    /// Whether a red main holds the repo's merges, all but a `fixes_main`
    /// ticket's (order.md, Amendment 2026-12-12). `false` turns off the
    /// hold alone: main is still red by `main_checks`, alerts, orders its
    /// fix first and lets a head that fails only main's checks wait
    /// `main_red`. Default `true`.
    #[serde(default = "default_red_main_holds_merges")]
    pub red_main_holds_merges: bool,
    /// `[repos.<repo>.pull_requests]` (move.md, Amendment 2026-12-12, F9):
    /// whether yard opens the repo's PRs as drafts, with which labels, and
    /// the checks a draft's head is judged against. Absent: PRs open ready.
    #[serde(default)]
    pub pull_requests: PullRequests,
    /// `[repos.<repo>.second_review]` (move.md, "A second review for named
    /// paths"): the path prefixes whose change waits at merge for a review
    /// from a third model family or the approval of `role`. Absent: no head
    /// waits for one.
    #[serde(default)]
    pub second_review: Option<SecondReview>,
    /// Optional: this repo's most lanes on any one host, under the host's
    /// own cap (repos.md section 5). Unset, it may use the whole host.
    #[serde(default)]
    pub lanes: Option<u32>,
    /// Optional: this repo's most builds at once on any one host.
    #[serde(default)]
    pub builds: Option<u32>,
    /// Available memory a build of this repo needs before it starts, in GB:
    /// its measured peak. 0 checks only the host's floor.
    #[serde(default)]
    pub build_mem_gb: u64,
    /// Free space the lanes disk must have, over its floor, before a build
    /// of this repo starts, in GB: one cold build directory's size.
    #[serde(default)]
    pub build_free_gb: u64,
    /// How many days a passed check's receipt answers a later check of the
    /// same tree on the same host (pipeline.md section 5). 0 uses none.
    #[serde(default = "default_receipt_days")]
    pub receipt_days: u32,
    /// The pipeline its tickets run: a `[pipeline.<name>]`'s name, or one
    /// per kind (`{ task = "default", bug = "default", sweep = "sweep" }`).
    /// Unset, or a kind not named: the built-in `default`, or the
    /// `[pipeline.default]` config gives.
    #[serde(default)]
    pub pipeline: Option<crate::conductor::pipeline_load::PipelineSetting>,
    /// This repo's own `ticket.md` and `pr.md` (descriptions.md, section
    /// 7), each resolved as `[jobs] briefs` is. Unset: `[jobs] templates`'.
    #[serde(default)]
    pub ticket_template: Option<PathBuf>,
    #[serde(default)]
    pub pr_template: Option<PathBuf>,
    /// This repo's own briefs directory (repos.md, "A repo's own briefs"),
    /// resolved as `[jobs] briefs` is: a file in it wins over the same file
    /// in `[jobs] briefs` for jobs of this repo's tickets. Unset: none.
    #[serde(default)]
    pub briefs: Option<PathBuf>,
    /// Where a build a job runs through `yard slot run` keeps its output
    /// (repos.md section 3): `slot`, the slot's directory through
    /// `check_env`; `worktree`, the lane's worktree, taking only the slot.
    #[serde(default)]
    pub job_build_dir: JobBuildDir,
    /// The most a slot directory (`{slot_dir}`) may hold, in GB: one over it
    /// is removed before the next build in it. Unset: no cap.
    #[serde(default)]
    pub cache_max_gb: Option<u64>,
}

/// `[repos.<name>] job_build_dir`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobBuildDir {
    #[default]
    Slot,
    Worktree,
}

fn default_red_main_holds_merges() -> bool {
    true
}

fn default_receipt_days() -> u32 {
    3
}

/// `[repos.<repo>.release_hold]` (order.md, Amendment 2026-12-09).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseHold {
    /// The workflow's file name, such as `release.yml`. Required.
    pub workflow: String,
    /// The run events that may count. A run of any other event never does.
    #[serde(default = "default_release_events")]
    pub events: Vec<String>,
    /// Job names: a run counts only when, for each, it has a job whose name
    /// is that name or begins with it and whose conclusion is not `skipped`.
    /// Empty: every run of a listed event counts.
    #[serde(default)]
    pub jobs: Vec<String>,
}

/// `[repos.<repo>.pull_requests]` (move.md, Amendment 2026-12-12, F9).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PullRequests {
    /// Open each PR as a draft, and mark it ready once the last review round
    /// ends with no open finding.
    #[serde(default)]
    pub draft: bool,
    /// Labels a PR is opened with, so a workflow that reads one sees it from
    /// the first run.
    #[serde(default)]
    pub labels: Vec<String>,
    /// The checks a draft's head is judged against, in place of
    /// `required_checks`, until yard marks the PR ready.
    #[serde(default)]
    pub draft_checks: Vec<String>,
}

impl PullRequests {
    /// Why the setting cannot be used: `draft` with no `draft_checks`
    /// (D-631-1), or an empty name in a list.
    fn check(&self) -> Result<(), String> {
        if self.draft && self.draft_checks.is_empty() {
            return Err(
                "draft = true needs draft_checks: the checks a draft's head is judged \
                        against"
                    .into(),
            );
        }
        if self.labels.iter().any(|label| label.trim().is_empty()) {
            return Err("labels holds an empty name".into());
        }
        if self
            .draft_checks
            .iter()
            .any(|check| check.trim().is_empty())
        {
            return Err("draft_checks holds an empty name".into());
        }
        Ok(())
    }

    /// The checks a head is judged against: `draft_checks` while GitHub shows
    /// the PR as a draft, else `required`. A PR that is ready is judged on
    /// `required` however it became ready.
    pub fn expected<'a>(&'a self, required: &'a [String], is_draft: bool) -> &'a [String] {
        match self.draft && is_draft {
            true => &self.draft_checks,
            false => required,
        }
    }
}

fn default_release_events() -> Vec<String> {
    vec!["schedule".to_string(), "workflow_dispatch".to_string()]
}

impl ReleaseHold {
    /// Why the setting cannot be used, naming the key: a blank `workflow`,
    /// an empty `events`, or an empty name in `events` or `jobs`.
    fn check(&self) -> Result<(), String> {
        if self.workflow.trim().is_empty() {
            return Err("workflow is empty: name the workflow's file, such as release.yml".into());
        }
        if self.events.is_empty() {
            return Err("events is empty: no run could count".into());
        }
        if self.events.iter().any(|event| event.trim().is_empty()) {
            return Err("events holds an empty name".into());
        }
        if self.jobs.iter().any(|job| job.trim().is_empty()) {
            return Err("jobs holds an empty name".into());
        }
        Ok(())
    }
}

/// `[repos.<repo>.second_review]` (move.md, "A second review for named
/// paths").
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecondReview {
    /// Path prefixes, relative to the repo root, matched as `deep_paths`
    /// are. A head whose diff touches one waits for a review by a model
    /// family no build, fix or first review of the ticket used, or for
    /// `role`'s approval (`yard approve`).
    #[serde(default)]
    pub paths: Vec<String>,
    /// The role whose approval of the head stands in for the second review,
    /// and the only approval a change to what a required check does takes.
    pub role: String,
    /// Path prefixes, besides the files the repo's `check`, `check_tests`,
    /// `format` and `merge_check` name, whose change changes what a
    /// required check does: such a head waits for `role`'s approval.
    #[serde(default)]
    pub check_paths: Vec<String>,
}

impl SecondReview {
    /// Why the setting cannot be used, naming the key: a blank `role` or
    /// an empty prefix.
    fn check(&self) -> Result<(), String> {
        if self.role.trim().is_empty() {
            return Err("role is empty: name the role whose approval stands in".into());
        }
        let blank = |list: &[String]| {
            list.iter()
                .any(|path| path.trim_matches('/').trim().is_empty())
        };
        if blank(&self.paths) {
            return Err("paths holds an empty prefix, which would match every file".into());
        }
        if blank(&self.check_paths) {
            return Err("check_paths holds an empty prefix, which would match every file".into());
        }
        Ok(())
    }
}

/// The prefix every repo's check-change gate holds: GitHub Actions workflows.
pub const WORKFLOW_PATH: &str = ".github/workflows";

/// What the conductor's merge step reads of a repo's `second_review`: the
/// review paths, the paths that change what a required check does (the
/// key's `check_paths` and the files the repo's commands name), and the
/// role.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SecondReviewGate {
    pub paths: Vec<String>,
    pub check_paths: Vec<String>,
    pub role: String,
}

/// `[repos.<repo>] quiet_close` (move.md section 4a). `days` is required;
/// `base_runs` absent is 0, days alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuietClose {
    /// Whole days since the sighting hold was set.
    pub days: u32,
    /// Different commits of the base branch with a workflow run on it that
    /// finished `success` or `failure` since the hold was set.
    #[serde(default)]
    pub base_runs: u32,
}

/// `[repos.<repo>.export]` (move.md section 8).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Export {
    /// One process label per state. The import's map is many to one, so it
    /// cannot be read backwards.
    #[serde(default)]
    pub state: BTreeMap<ExportState, String>,
}

/// The coarse state an export compares: never the taker (D-166-1, item 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportState {
    Ready,
    Blocked,
    Parked,
}

impl ExportState {
    pub fn word(self) -> &'static str {
        match self {
            ExportState::Ready => "ready",
            ExportState::Blocked => "blocked",
            ExportState::Parked => "parked",
        }
    }
}

impl ImportState {
    /// The coarse state this import entry gives.
    pub fn coarse(&self) -> ExportState {
        match self {
            ImportState::Word(StateWord::Ready) => ExportState::Ready,
            ImportState::Word(StateWord::Blocked) => ExportState::Blocked,
            ImportState::Park { .. } => ExportState::Parked,
        }
    }
}

/// `[repos.<repo>.import]` (move.md section 3).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    /// Label to kind.
    #[serde(default)]
    pub kind: BTreeMap<String, crate::store::TicketKind>,
    /// Rules that set `diagnose_first`.
    #[serde(default)]
    pub diagnose_first: Vec<DiagnoseFirst>,
    /// An issue with one of these is never imported.
    #[serde(default)]
    pub skip_labels: Vec<String>,
    /// An issue with one of these is imported `low` (order.md section 5).
    #[serde(default)]
    pub low_labels: Vec<String>,
    /// An issue with one of these is imported marked `fixes_main`.
    #[serde(default)]
    pub fixes_main_labels: Vec<String>,
    /// The kind of an issue with no mapped label, or two that disagree.
    #[serde(default = "default_kind")]
    pub default_kind: crate::store::TicketKind,
    /// Process label to the state at import.
    #[serde(default)]
    pub state: BTreeMap<String, ImportState>,
    /// What a blocking sentence that matches a pattern does, in order.
    #[serde(default)]
    pub blockers: Vec<BlockerRule>,
    /// Who takes the park of a blocked issue nothing else resolved; the
    /// triage role when unset.
    #[serde(default)]
    pub unmapped_blocker: Option<String>,
    /// A regex over a comment: its first group is a ruling's id.
    #[serde(default)]
    pub ruling_pattern: Option<String>,
    /// A regex over a comment that marks it as a plan.
    #[serde(default)]
    pub plan_pattern: Option<String>,
    /// A regex: a sentence or list item it matches is a blocking sentence.
    #[serde(default = "default_blocked_marker")]
    pub blocked_marker: String,
    /// The role that triages: takes the parks of unmapped issues and gates.
    #[serde(default = "default_triage_role")]
    pub triage: String,
    /// The role that takes a park file's park when it names none.
    #[serde(default = "default_scheduler_role")]
    pub scheduler: String,
}

impl Default for Import {
    fn default() -> Import {
        Import {
            kind: BTreeMap::new(),
            diagnose_first: Vec::new(),
            skip_labels: Vec::new(),
            low_labels: Vec::new(),
            fixes_main_labels: Vec::new(),
            default_kind: default_kind(),
            state: BTreeMap::new(),
            blockers: Vec::new(),
            unmapped_blocker: None,
            ruling_pattern: None,
            plan_pattern: None,
            blocked_marker: default_blocked_marker(),
            triage: default_triage_role(),
            scheduler: default_scheduler_role(),
        }
    }
}

/// The default `blocked_marker` (D-70-1).
pub const DEFAULT_BLOCKED_MARKER: &str = r"(?i)\bblock(s|ed|er|ing)?\b";

fn default_kind() -> crate::store::TicketKind {
    crate::store::TicketKind::Task
}

fn default_blocked_marker() -> String {
    DEFAULT_BLOCKED_MARKER.to_string()
}

fn default_triage_role() -> String {
    "surveyor".to_string()
}

fn default_scheduler_role() -> String {
    "flywheel".to_string()
}

impl Import {
    /// Each regex compiles, and those that must have a group have one.
    fn check(&self) -> Result<(), String> {
        let compile = |what: &str, pattern: &str, groups: bool| {
            let regex = regex::Regex::new(pattern).map_err(|error| format!("{what}: {error}"))?;
            match groups && regex.captures_len() < 2 {
                true => Err(format!("{what} {pattern:?} has no group")),
                false => Ok(()),
            }
        };
        compile("blocked_marker", &self.blocked_marker, false)?;
        if let Some(pattern) = &self.ruling_pattern {
            compile("ruling_pattern", pattern, true)?;
        }
        if let Some(pattern) = &self.plan_pattern {
            compile("plan_pattern", pattern, false)?;
        }
        for rule in &self.blockers {
            let date = rule.then == BlockerThen::Hold(HoldWord::Date);
            compile("a blocker pattern", &rule.pattern, date)?;
        }
        Ok(())
    }
}

/// `{ title_prefix = "..." }`: an issue whose title starts so gets the
/// diagnose step.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiagnoseFirst {
    pub title_prefix: String,
}

/// A state map's value: `"ready"`, `"blocked"` or `{ park = "<taker>" }`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum ImportState {
    Word(StateWord),
    Park { park: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateWord {
    Ready,
    Blocked,
}

/// `[[repos.<repo>.import.blockers]]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockerRule {
    pub pattern: String,
    pub then: BlockerThen,
}

/// `{ hold = "date" }`, `{ hold = "sighting" }`, `{ gate = "<title>" }` or
/// `{ park = "<taker>" }`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockerThen {
    Hold(HoldWord),
    Gate(String),
    Park(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldWord {
    Date,
    Sighting,
}

/// What resets the reviews after a merge of main that git does not make
/// itself: a repo's `merge_full_review_lines`, `merge_uncounted` and
/// `merge_always_full`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeMeasure {
    pub limit: u32,
    pub uncounted: Vec<Glob>,
    pub always_full: Vec<Glob>,
}

impl Default for MergeMeasure {
    fn default() -> MergeMeasure {
        MergeMeasure {
            limit: DEFAULT_MERGE_FULL_REVIEW_LINES,
            uncounted: Vec::new(),
            always_full: Vec::new(),
        }
    }
}

/// The default `merge_full_review_lines`.
pub const DEFAULT_MERGE_FULL_REVIEW_LINES: u32 = 30;

fn default_merge_full_review_lines() -> u32 {
    DEFAULT_MERGE_FULL_REVIEW_LINES
}

/// A limit of zero would reset the reviews on every resolution.
fn at_least_one_line<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    use serde::de::Error;
    match u32::deserialize(deserializer)? {
        0 => Err(D::Error::custom(
            "merge_full_review_lines must be at least 1",
        )),
        lines => Ok(lines),
    }
}

/// `[repos."<owner>/<name>".docs]`: the files a job's brief names for it to
/// read, never their text (move.md section 9).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Docs {
    /// Named to every job.
    #[serde(default)]
    pub always: Vec<String>,
    /// Named to a job of the step, by job kind: `build`, `fix`, `review` and
    /// so on.
    #[serde(default)]
    pub by_step: HashMap<JobKind, Vec<String>>,
    /// Named when the ticket carries the label.
    #[serde(default)]
    pub by_label: BTreeMap<String, Vec<String>>,
    /// Named to a fix, review or verify when the branch's diff touches a path
    /// under the key: a path prefix in which `*` matches one directory.
    #[serde(default)]
    pub by_path: BTreeMap<String, Vec<String>>,
    /// A line given after the list.
    #[serde(default)]
    pub rule: Option<String>,
}

impl Docs {
    /// Whether a job of `kind` is named the `by_path` lists: a fix, review
    /// or verify, which read a diff.
    pub fn reads_diff(kind: JobKind) -> bool {
        matches!(
            kind,
            JobKind::Fix | JobKind::Review | JobKind::Behaviour | JobKind::Verify
        )
    }

    /// The files named to a job of `kind` on a ticket with `labels` whose
    /// branch changes `changed`, each once, in order: `always`, the step's
    /// list, the lists of the labels the ticket carries, then, for a job
    /// [`Docs::reads_diff`] holds for, the lists of the paths `changed`
    /// touches.
    pub fn named(&self, kind: JobKind, labels: &[String], changed: &[String]) -> Vec<String> {
        let by_label = self
            .by_label
            .iter()
            .filter(|(label, _)| labels.contains(label))
            .flat_map(|(_, files)| files);
        let by_path = self
            .by_path
            .iter()
            .filter(|(prefix, _)| {
                Docs::reads_diff(kind) && changed.iter().any(|path| under(prefix, path))
            })
            .flat_map(|(_, files)| files);
        let mut named: Vec<String> = Vec::new();
        for file in self
            .always
            .iter()
            .chain(self.by_step.get(&kind).into_iter().flatten())
            .chain(by_label)
            .chain(by_path)
        {
            if !named.contains(file) {
                named.push(file.clone());
            }
        }
        named
    }
}

/// Whether `path` is under the `by_path` key `prefix`: a path prefix in which
/// a `*` part matches one whole directory. The last part is a plain prefix:
/// `crates/*/tests/` covers `crates/a/tests/x.rs`, `Cargo.toml` covers only
/// the root's `Cargo.toml` and names that begin with it.
fn under(prefix: &str, path: &str) -> bool {
    let mut rest = path;
    let mut parts = prefix.split('/').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return match part {
                // One directory: a file directly under the parent is no match.
                "*" => rest
                    .split_once('/')
                    .is_some_and(|(directory, _)| !directory.is_empty()),
                part => rest.starts_with(part),
            };
        }
        let Some((directory, after)) = rest.split_once('/') else {
            return false;
        };
        if part != "*" && part != directory {
            return false;
        }
        rest = after;
    }
    true
}

/// One `[[repos."<owner>/<name>".environment_hints]]` entry: `hint` is added
/// to the `seen` of a park whose text holds `pattern`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentHint {
    #[serde(deserialize_with = "not_empty")]
    pub pattern: String,
    #[serde(deserialize_with = "not_empty")]
    pub hint: String,
}

fn not_empty<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    use serde::de::Error;
    match String::deserialize(deserializer)? {
        text if text.is_empty() => Err(D::Error::custom(
            "an environment hint's pattern and hint may not be empty",
        )),
        text => Ok(text),
    }
}

/// The default `ci_start_minutes`, and the window for a repo not in the config.
pub const DEFAULT_CI_START_MINUTES: u32 = 15;

/// How long a model job may run when `[jobs]` names no `job_timeout_secs`:
/// four hours.
pub const DEFAULT_JOB_TIMEOUT_SECS: u64 = 4 * 3600;

fn default_job_timeout_secs() -> u64 {
    DEFAULT_JOB_TIMEOUT_SECS
}

/// A timeout of zero would fail every model job as soon as it starts.
fn at_least_one_second<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    use serde::de::Error;
    match u64::deserialize(deserializer)? {
        0 => Err(D::Error::custom("job_timeout_secs must be at least 1")),
        secs => Ok(secs),
    }
}

/// The default `[jobs] session_keep_days`.
pub const DEFAULT_SESSION_KEEP_DAYS: u64 = 60;

fn default_session_keep_days() -> u64 {
    DEFAULT_SESSION_KEEP_DAYS
}

/// Zero days would let a harness delete a session at its next start.
fn keep_days_at_least_one<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u64, D::Error> {
    use serde::de::Error;
    match u64::deserialize(deserializer)? {
        0 => Err(D::Error::custom("session_keep_days must be at least 1")),
        days => Ok(days),
    }
}

fn default_ci_start_minutes() -> u32 {
    DEFAULT_CI_START_MINUTES
}

/// A window of zero would park every PR with no checks as soon as it is pushed.
fn at_least_one_minute<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    use serde::de::Error;
    match u32::deserialize(deserializer)? {
        0 => Err(D::Error::custom("ci_start_minutes must be at least 1")),
        minutes => Ok(minutes),
    }
}

impl Repo {
    /// How long a PR at the pushed head may wait with no check started on it.
    pub fn ci_start(&self) -> Duration {
        Duration::from_secs(60 * u64::from(self.ci_start_minutes))
    }

    /// The repo's second review as the merge step reads it, or `None` when
    /// it sets none. A command names a file when its first word holds a
    /// `/`: `scripts/check --all` names `scripts/check`. Yard reads no
    /// further into a command (D-630-1, item 2).
    pub fn second_review_gate(&self) -> Option<SecondReviewGate> {
        let second = self.second_review.as_ref()?;
        // A workflow file defines the required checks: a change under it is
        // always a check change, listed or not (D-630-1, item 2 (a)).
        let mut check_paths = vec![WORKFLOW_PATH.to_string()];
        for path in &second.check_paths {
            if !check_paths.contains(path) {
                check_paths.push(path.clone());
            }
        }
        let commands = [
            Some(&self.check),
            self.check_tests.as_ref(),
            self.format.as_ref(),
            self.merge_check.as_ref(),
        ];
        for command in commands.into_iter().flatten() {
            let Some(first) = command.split_whitespace().next() else {
                continue;
            };
            let path = first.trim_start_matches("./");
            if first.contains('/')
                && !first.starts_with('/')
                && !check_paths.iter().any(|p| p == path)
            {
                check_paths.push(path.to_string());
            }
        }
        Some(SecondReviewGate {
            paths: second.paths.clone(),
            check_paths,
            role: second.role.clone(),
        })
    }

    /// The repo's measure of a merge resolution.
    pub fn merge_measure(&self) -> MergeMeasure {
        MergeMeasure {
            limit: self.merge_full_review_lines,
            uncounted: self.merge_uncounted.clone(),
            always_full: self.merge_always_full.clone(),
        }
    }

    /// [`Repo::ci_start`] at the default window, for a repo not in the config.
    pub fn default_ci_start() -> Duration {
        Duration::from_secs(60 * u64::from(DEFAULT_CI_START_MINUTES))
    }
}

/// The hints whose `pattern` is a case-sensitive substring of a park's text,
/// in config order.
pub fn environment_hints<'a>(hints: &'a [EnvironmentHint], text: &str) -> Vec<&'a str> {
    hints
        .iter()
        .filter(|hint| text.contains(&hint.pattern))
        .map(|hint| hint.hint.as_str())
        .collect()
}

/// Whether any of `paths` is under one of `deep_paths`. A prefix matches
/// whole path components: `yard/src/store` covers `yard/src/store/mod.rs`,
/// not `yard/src/storefront.rs`.
pub fn touches_deep(deep_paths: &[String], paths: &[String]) -> bool {
    !paths_under(deep_paths, paths).is_empty()
}

/// The paths of `paths` under one of `prefixes`, in their order, matched as
/// [`touches_deep`] matches.
pub fn paths_under(prefixes: &[String], paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .filter(|path| {
            prefixes.iter().any(|prefix| {
                let prefix = prefix.trim_end_matches('/');
                *path == prefix
                    || path
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
        })
        .cloned()
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Host {
    /// How many lanes may run at once.
    pub lanes: u32,
    /// How many builds and checks may run at once, apart from lanes.
    pub builds: u32,
    /// Optional: how many model jobs may run at once (worker.md section
    /// 6a). Absent, the lane cap is the job cap.
    #[serde(default)]
    pub jobs: Option<u32>,
    /// Optional: the file holding the token this host's worker registers
    /// with. Set, the host's jobs run through its worker; absent, in `yardd`.
    #[serde(default)]
    pub worker_token: Option<PathBuf>,
    /// For a host that runs in `yardd`, the guards `worker.toml` sets for a
    /// worker's host (repos.md section 5): the disks a build writes to,
    /// besides the lanes disk (`worktrees`, 20 GB unless an entry names it).
    #[serde(default)]
    pub disks: Vec<crate::gauges::DiskFloor>,
    /// The floor on available memory, in percent. Default 10.
    #[serde(default = "crate::gauges::default_min_avail_mem_pct")]
    pub min_avail_mem_pct: u32,
    /// The ceiling on memory pressure, Linux only. Default none.
    #[serde(default)]
    pub max_mem_pressure: Option<u32>,
    /// The ceiling on the 10-second CPU pressure, Linux only: past it the
    /// host takes no ticket and starts no build, and its builds start 30
    /// seconds apart (repos.md, Amendment 2026-12-12). Default none.
    #[serde(default)]
    pub max_cpu_pressure: Option<u32>,
    /// The `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` each check on this
    /// host gets, unless its `check_env` names them; none divides the
    /// host's cores by its `builds` cap (repos.md section 5 and Amendment
    /// 2026-12-12). A worker's host takes `worker.toml`'s. Default none.
    #[serde(default)]
    pub build_threads: Option<u32>,
    /// Free space on the lanes disk, in GB, under which idle worktrees'
    /// build output is cleared before a launch (repos.md section 5).
    /// In effect the threshold is the higher of this and the lanes disk's
    /// `min_free_gb` (D-438-2). Default 30.
    #[serde(default = "crate::gauges::default_clear_below_gb")]
    pub clear_below_gb: u64,
    /// Optional: whether a running job on this host is given messages
    /// (`docs/design/harness.md` section 2, "The path"). False answers each
    /// `ended`, so a decision or a note reaches the next brief instead.
    /// Default true.
    #[serde(default = "yes")]
    pub send_mid_run: bool,
    /// For a host that runs in `yardd`, the `RUST_TEST_THREADS` each model
    /// job it launches gets (worker.md section 6c); 0 sets nothing. A
    /// worker's host takes `worker.toml`'s. Default 4.
    #[serde(default = "default_test_threads")]
    pub test_threads: u32,
}

/// The `RUST_TEST_THREADS` a lane's model job gets when its host sets none
/// (worker.md section 6c).
pub fn default_test_threads() -> u32 {
    4
}

impl Host {
    /// `host`'s `test_threads`; the default for a host the config does not
    /// list.
    pub fn test_threads_of(config: &Config, host: &str) -> u32 {
        config
            .hosts
            .get(host)
            .map_or_else(default_test_threads, |h| h.test_threads)
    }

    /// `host`'s `build_threads`; none for a host the config does not list.
    pub fn build_threads_of(config: &Config, host: &str) -> Option<u32> {
        config.hosts.get(host).and_then(|h| h.build_threads)
    }

    /// `host`'s `send_mid_run`; true for a host the config does not list,
    /// such as the review worker's.
    pub fn sends_mid_run(config: &Config, host: &str) -> bool {
        config.hosts.get(host).is_none_or(|h| h.send_mid_run)
    }

    /// The guards yardd keeps for this host when it runs in process.
    pub fn guards(&self) -> crate::gauges::Guards {
        crate::gauges::Guards {
            disks: self.disks.clone(),
            min_avail_mem_pct: self.min_avail_mem_pct,
            max_mem_pressure: self.max_mem_pressure,
            max_cpu_pressure: self.max_cpu_pressure,
            clear_below_gb: self.clear_below_gb,
        }
    }
}

/// The GitHub API and the two Apps: agents act through one, the review
/// status is posted through the other.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitHub {
    /// The API root: `https://api.github.com` for github.com.
    pub api: String,
    pub agents: App,
    pub reviewer: App,
    /// Seconds between two reads of each configured repo's issues (move.md
    /// section 5); 0 reads them on every tick.
    #[serde(default = "default_issue_poll_secs")]
    pub issue_poll_secs: u64,
}

fn default_issue_poll_secs() -> u64 {
    300
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub app_id: u64,
    /// The App's private key file. Read at use, never copied. For tests and
    /// the scratch setup; the box uses `key_credential`.
    #[serde(default)]
    pub key_path: Option<PathBuf>,
    /// The name of the App's key in `$CREDENTIALS_DIRECTORY`, where
    /// systemd's `LoadCredential=` puts it for `yardd` alone. The config
    /// load does not read it; `yardd` does, at startup.
    #[serde(default)]
    pub key_credential: Option<String>,
}

impl App {
    /// The key file: `key_path`, or `key_credential` in
    /// `$CREDENTIALS_DIRECTORY`. An error when that is unset.
    pub fn key_file(&self) -> Result<PathBuf, String> {
        let dir = std::env::var_os("CREDENTIALS_DIRECTORY").map(PathBuf::from);
        self.key_file_in(dir.as_deref())
    }

    /// [`App::key_file`] with `dir` as `$CREDENTIALS_DIRECTORY`.
    pub fn key_file_in(&self, dir: Option<&Path>) -> Result<PathBuf, String> {
        match (&self.key_path, &self.key_credential) {
            (Some(path), _) => Ok(path.clone()),
            (None, Some(name)) => match dir {
                Some(dir) if !dir.as_os_str().is_empty() => Ok(dir.join(name)),
                _ => Err(format!(
                    "key_credential {name}: $CREDENTIALS_DIRECTORY is unset; systemd sets it \
                     for yardd from LoadCredential="
                )),
            },
            (None, None) => Err("neither key_path nor key_credential is set".to_string()),
        }
    }
}

/// How jobs run: model jobs in their harness (`[harness.<name>]`), the
/// repo's check for the check.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Jobs {
    /// Where the runner keeps one dir per job.
    pub state: PathBuf,
    /// The brief templates, one `<kind>.md` per model job kind.
    pub briefs: PathBuf,
    /// The directory of `ticket.md` and `pr.md` (descriptions.md, section
    /// 7). Unset: `templates` beside the config, and the shipped file for
    /// one not there.
    #[serde(default)]
    pub templates: Option<PathBuf>,
    /// The root of the per-lane temp dirs the check runs with.
    pub check_tmp: PathBuf,
    /// How long a check may run before it is killed and fails.
    pub check_timeout_secs: u64,
    /// How long a model job may run before it is cancelled and fails. At
    /// least 1.
    #[serde(
        default = "default_job_timeout_secs",
        deserialize_with = "at_least_one_second"
    )]
    pub job_timeout_secs: u64,
    /// How many days a harness keeps the session file of a lane's author
    /// session, where the harness has a setting for it
    /// (`docs/design/pipeline.md`, section 4). At least 1.
    #[serde(
        default = "default_session_keep_days",
        deserialize_with = "keep_days_at_least_one"
    )]
    pub session_keep_days: u64,
    /// Environment names the check inherits besides `PATH`, `HOME`, `USER`,
    /// `LANG`, `CARGO_HOME` and `RUSTUP_HOME`.
    #[serde(default)]
    pub check_env: Vec<String>,
    /// The `PATH` model jobs and the check run with, and a bare harness
    /// program is looked up on. Required and not empty: nothing of
    /// `yardd`'s own `PATH` reaches a job (settings.md, "What a check runs
    /// with"). Absent, the load fails with [`no_jobs_path`].
    #[serde(default)]
    pub path: String,
    /// How long a harness may give no output before it is
    /// stopped. At least 1.
    #[serde(default = "default_idle_secs")]
    pub idle_secs: u64,
    /// The same while a tool the model called runs. At least 1.
    #[serde(default = "default_tool_idle_secs")]
    pub tool_idle_secs: u64,
}

fn default_idle_secs() -> u64 {
    300
}

fn default_tool_idle_secs() -> u64 {
    1800
}

/// `[harness.<name>]`: a program model jobs run in, and the models it
/// serves. Its name is one yard has a driver for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Harness {
    /// A name on the jobs' `PATH`, or a path.
    pub program: String,
    /// The model names it serves, or prefixes of them.
    pub models: Vec<String>,
    /// Whether its jobs get the caller's environment. A helper job refuses
    /// a harness that does not (`docs/design/harness.md`, section 1).
    #[serde(default = "yes")]
    pub carries_env: bool,
}

fn yes() -> bool {
    true
}

impl Harness {
    /// Whether it serves `model`: one of its `models` is the name or a
    /// prefix of it.
    pub fn serves(&self, model: &str) -> bool {
        self.models
            .iter()
            .any(|prefix| model.starts_with(prefix.as_str()))
    }
}

/// The models each kind of model job runs on (`docs/design/models.md`,
/// section 1). The check is not a model job. Every step is a list, or a table
/// of one list per ticket tier.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Models {
    pub diagnose: Step,
    pub build: Step,
    pub review: Step,
    pub behaviour: Step,
    pub questions: Step,
    pub fix: Step,
    pub verify: Step,
    /// A thread's summary for the console. Absent, the `fix` list
    /// (`docs/design/models.md`, section 1).
    #[serde(default)]
    pub summarise: Option<Step>,
    /// `[[models.pool]]`: model entries a set list may name, each taken
    /// whole by its name (`docs/design/settings.md`, "The pool"). Kept:
    /// only the file adds one.
    #[serde(default)]
    pub pool: Vec<Model>,
}

impl Models {
    /// The `summarise` step, or the `fix` step when none is set.
    pub fn summarise(&self) -> &Step {
        self.summarise.as_ref().unwrap_or(&self.fix)
    }

    /// The `display` of the entry a `kind` job's recorded `model` came from:
    /// the entry on that step's list for the `tier` the job ran under whose
    /// recorded identity is `model` (`<model>:<effort>` for an entry with an
    /// effort, the model alone for one without). No other step's or tier's
    /// entry is read; `None` when that entry names no display, and for a
    /// kind the console does not name.
    pub fn display(&self, kind: JobKind, tier: Tier, model: &str) -> Option<&str> {
        let step = match kind {
            JobKind::Review => &self.review,
            JobKind::Behaviour => &self.behaviour,
            _ => return None,
        };
        step.get(tier)
            .iter()
            .find(|entry| entry.recorded() == model)?
            .display
            .as_deref()
    }

    /// The list of a `kind` job, by tier; `None` for a kind with none.
    pub fn of(&self, kind: JobKind) -> Option<&Step> {
        Some(match kind {
            JobKind::Diagnose => &self.diagnose,
            JobKind::Build => &self.build,
            JobKind::Review => &self.review,
            JobKind::Behaviour => &self.behaviour,
            JobKind::Questions => &self.questions,
            JobKind::Fix => &self.fix,
            JobKind::Verify => &self.verify,
            _ => return None,
        })
    }

    /// Whether an entry of any step's list, at any tier, carries `harness`:
    /// a `not-harness:` mark naming no such entry is refused (move.md
    /// section 9).
    pub fn carries_harness(&self, harness: &str) -> bool {
        self.steps().iter().any(|(_, step)| {
            Tier::ALL
                .iter()
                .flat_map(|tier| step.get(*tier))
                .any(|entry| entry.harness.as_deref() == Some(harness))
        })
    }

    /// Every step, by its key.
    fn steps(&self) -> [(&'static str, &Step); 8] {
        [
            ("diagnose", &self.diagnose),
            ("build", &self.build),
            ("review", &self.review),
            ("behaviour", &self.behaviour),
            ("questions", &self.questions),
            ("fix", &self.fix),
            ("verify", &self.verify),
            ("summarise", self.summarise()),
        ]
    }

    /// The steps whose families wrote the change, and those that must run on
    /// another family.
    fn authors(&self) -> [&Step; 2] {
        [&self.build, &self.fix]
    }

    /// A review, behaviour or verify list with no entry of a family outside
    /// every build and fix list could reach a review nobody may run.
    fn check_families(&self) -> Result<(), String> {
        let authors: Vec<&str> = self
            .authors()
            .iter()
            .flat_map(|step| Tier::ALL.map(|tier| step.get(tier)))
            .flatten()
            .map(|entry| entry.family.as_str())
            .collect();
        for (name, step) in [
            ("review", &self.review),
            ("behaviour", &self.behaviour),
            ("verify", &self.verify),
        ] {
            for tier in Tier::ALL {
                let list = step.get(tier);
                if list
                    .iter()
                    .all(|entry| authors.contains(&entry.family.as_str()))
                {
                    return Err(format!(
                        "[models] {name} at tier {tier} has no entry of a family outside \
                         the build and fix lists ({}): no {name} job could run",
                        authors.join(", ")
                    ));
                }
            }
        }
        Ok(())
    }
}

/// One step's models: an ordered list per ticket tier. Written as one table
/// (a list of one), a list for every tier, or a table of `small`, `normal`
/// and `deep`, each a list or one table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Step(pub Tiers<Vec<Model>>);

impl Step {
    /// The list a job of the ticket's `tier` walks, in preference order.
    pub fn get(&self, tier: Tier) -> &[Model] {
        self.0.get(tier)
    }
}

/// A list, or one table as a list of one. Never empty.
fn list<E: serde::de::Error>(value: toml::Value) -> Result<Vec<Model>, E> {
    let list = match value {
        toml::Value::Array(_) => value.try_into::<Vec<Model>>(),
        value => value.try_into::<Model>().map(|model| vec![model]),
    }
    .map_err(E::custom)?;
    match list.is_empty() {
        true => Err(E::custom("a model list with no entry")),
        false => Ok(list),
    }
}

impl<'de> Deserialize<'de> for Step {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Step, D::Error> {
        use serde::de::Error;
        let value = toml::Value::deserialize(deserializer)?;
        let tiered = value
            .as_table()
            .is_some_and(|table| !table.contains_key("model"));
        if !tiered {
            let list = list(value)?;
            return Ok(Step(Tiers {
                small: list.clone(),
                normal: list.clone(),
                deep: list,
            }));
        }
        let tiers: Tiers<toml::Value> = value.try_into().map_err(D::Error::custom)?;
        Ok(Step(Tiers {
            small: list(tiers.small)?,
            normal: list(tiers.normal)?,
            deep: list(tiers.deep)?,
        }))
    }
}

/// One value per review tier. All three are required.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tiers<T> {
    pub small: T,
    pub normal: T,
    pub deep: T,
}

impl<T> Tiers<T> {
    pub fn get(&self, tier: Tier) -> &T {
        match tier {
            Tier::Small => &self.small,
            Tier::Normal => &self.normal,
            Tier::Deep => &self.deep,
        }
    }
}

/// One entry of a step's list: a model at an effort.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub model: String,
    pub effort: Option<String>,
    /// The model's family. A review or verify job never runs on the family
    /// of the build or fix model.
    pub family: String,
    /// The subscription the model draws on. Absent, `model:<model>`.
    #[serde(default)]
    pub provider: Option<String>,
    /// A limit inside the provider that applies to this model alone.
    #[serde(default)]
    pub quota_key: Option<String>,
    /// The model's name as a reader should see it. Used by the console only.
    #[serde(default)]
    pub display: Option<String>,
    /// The program the job's model runs in, `[a-z][a-z0-9-]*`. Read by the
    /// `not-harness:<name>` mark only (move.md section 9).
    #[serde(default, deserialize_with = "harness_name")]
    pub harness: Option<String>,
}

impl Model {
    /// The provider the entry draws on: its own, or `model:<model>`.
    pub fn provider(&self) -> String {
        match &self.provider {
            Some(provider) => provider.clone(),
            None => format!("model:{}", self.model),
        }
    }

    /// The entry as a job records its model: `<model>:<effort>`, or the
    /// model alone when the entry has no effort.
    pub fn recorded(&self) -> String {
        match &self.effort {
            Some(effort) => format!("{}:{effort}", self.model),
            None => self.model.clone(),
        }
    }
}

fn harness_name<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    use serde::de::Error;
    let name = String::deserialize(deserializer)?;
    let mut bytes = name.bytes();
    let valid = bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    match valid {
        true => Ok(Some(name)),
        false => Err(D::Error::custom(format!(
            "harness {name:?}: a harness name is [a-z][a-z0-9-]*"
        ))),
    }
}

fn default_lease_secs() -> u64 {
    2 * 60 * 60
}

/// The shortest merge lock lease. The keeper renews at a third of it, and
/// can fail for up to its 5 second busy wait after that tick, so a request
/// sent just before it reports failure has two thirds of the lease less 5
/// seconds left: more than the merge request's 30 second timeout only from
/// 60 seconds.
pub const MIN_MERGE_LOCK_LEASE_SECS: u64 = 60;

fn default_merge_lock_lease_secs() -> u64 {
    60
}

fn default_dispatch_stop_after() -> u32 {
    5
}

/// Why a config with no `PATH` for its jobs does not load: `key` names
/// the key (`[jobs] path` in yard.toml, `path` in a worker's file), and the
/// message gives this process's own `PATH` as a line to copy in, since
/// nothing falls back to it.
pub fn no_jobs_path(key: &str) -> String {
    let here = std::env::var_os("PATH").unwrap_or_default();
    let line = path_line(&here.to_string_lossy());
    format!(
        "{key} is not set: it is the PATH every job and check runs with, and nothing \
         falls back to this process's own. This process's PATH, to copy in: {line}"
    )
}

/// `path = <path>` as a TOML line, quoted as the file needs it.
pub fn path_line(path: &str) -> String {
    let mut quoted = String::new();
    for c in path.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            c if c.is_control() => quoted.push_str(&format!("\\u{:04X}", c as u32)),
            c => quoted.push(c),
        }
    }
    format!("path = \"{quoted}\"")
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("config {path}: {source}")]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
    #[error("config {path}: {message}")]
    Template { path: PathBuf, message: String },
    #[error("config {path}: {message}")]
    Roles { path: PathBuf, message: String },
}

/// Names that are not roles: the owner, yardd's own uid and every
/// addressee. A role name also lands in URL paths and identity names, so
/// it is held to a plain charset.
const RESERVED_NAMES: [&str; 4] = [crate::store::OWNER, "admin", "all", "yardd"];

/// Why a job `yardd` starts as its own child has no network API to reach.
pub const NO_JOB_API_URL: &str = "no address for yardd's network API, which a job yardd starts \
     on its own host reaches it at as its lane: set [client] url or [console] listen";

/// The keys of `[roles]` that are settings, not a role's table.
pub const STANDUP_KEYS: [&str; 2] = ["standup_chair", "standup_wait_minutes"];

/// The default `[roles] standup_wait_minutes`.
pub const DEFAULT_STANDUP_WAIT_MINUTES: u64 = 30;

/// `[roles] standup_chair` and `standup_wait_minutes` (roles.md section 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standup {
    /// The role that chairs the stand-up; `flywheel`, whose area it is,
    /// when unset.
    pub chair: String,
    /// Minutes after the stand-up opens that the chair's activation starts
    /// though the others have not all ended.
    pub wait_minutes: u64,
}

impl Default for Standup {
    fn default() -> Standup {
        Standup {
            chair: "flywheel".to_string(),
            wait_minutes: DEFAULT_STANDUP_WAIT_MINUTES,
        }
    }
}

/// Take `[roles] standup_chair` and `standup_wait_minutes` out of the
/// file's `[roles]` table: `None` when it has neither, so the text
/// deserializes as written; else their values.
fn standup_keys(table: &mut toml::Table) -> Result<Option<(Standup, bool)>, toml::de::Error> {
    let Some(toml::Value::Table(roles)) = table.get_mut("roles") else {
        return Ok(None);
    };
    if !STANDUP_KEYS.iter().any(|key| roles.contains_key(*key)) {
        return Ok(None);
    }
    let mut standup = Standup::default();
    let given = roles.contains_key("standup_chair");
    match roles.remove("standup_chair") {
        Some(toml::Value::String(chair)) => standup.chair = chair,
        Some(_) => {
            return Err(serde::de::Error::custom(
                "[roles] standup_chair is a role's name, a string",
            ));
        }
        None => {}
    }
    match roles.remove("standup_wait_minutes") {
        Some(toml::Value::Integer(minutes)) if minutes >= 1 => {
            standup.wait_minutes = minutes as u64
        }
        Some(_) => {
            return Err(serde::de::Error::custom(
                "[roles] standup_wait_minutes is a whole number of minutes, at least 1",
            ));
        }
        None => {}
    }
    Ok(Some((standup, given)))
}

/// Put `value` at `path` in `table`, making the tables on the way. A step
/// that is there and is not a table is refused.
fn put(table: &mut toml::Table, path: &[String], value: toml::Value) -> Result<(), String> {
    let Some((last, ways)) = path.split_last() else {
        return Err("an empty key".to_string());
    };
    let mut at = table;
    for (n, step) in ways.iter().enumerate() {
        let next = at
            .entry(step.clone())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        at = match next {
            toml::Value::Table(table) => table,
            _ => return Err(format!("{} is not a table", path[..=n].join("."))),
        };
    }
    at.insert(last.clone(), value);
    Ok(())
}

/// The role names of a config with no `[roles]` table.
pub const DEFAULT_ROLES: [&str; 3] = ["surveyor", "flywheel", "switchyard"];

impl Config {
    /// The hosts in the order the config file lists them.
    pub fn host_order(&self) -> Vec<&String> {
        let mut hosts: Vec<&String> = self.hosts.keys().collect();
        hosts.sort_by_key(|host| self.host_order.iter().position(|h| h == *host));
        hosts
    }

    /// Whether `host`'s jobs and git run in its worker: it has a
    /// `worker_token`.
    pub fn remote(&self, host: &str) -> bool {
        self.hosts
            .get(host)
            .is_some_and(|host| host.worker_token.is_some())
    }

    /// Whether `yardd` starts some job as its own child: the service host,
    /// or another host, has no `worker_token`.
    pub fn runs_in_process(&self) -> bool {
        std::iter::once(&self.service.host)
            .chain(self.hosts.keys())
            .any(|host| !self.remote(host))
    }

    /// The address a job `yardd` starts as its own child reaches its
    /// network API at, as `YARD_URL`: `[client] url` when set, else
    /// `http://` and `[console] listen`. With neither, why there is none:
    /// such a job may not start, since its `yard` would otherwise reach the
    /// socket as `yardd`'s own user, which is admin.
    pub fn job_api_url(&self) -> Result<String, String> {
        if let Some(url) = &self.client.url {
            return Ok(url.clone());
        }
        match &self.console {
            Some(console) => Ok(format!("http://{}", console.listen)),
            None => Err(NO_JOB_API_URL.to_string()),
        }
    }

    /// Why review trust (identities.md ticket 6) cannot hold under this
    /// config, or `None` when it can: `enforce` is not `on`, or `yardd`
    /// runs some host's jobs as its own children, which makes them admin.
    /// `yard review trust-on` is refused for it, and once trust is on
    /// `yardd` will not start with it.
    pub fn review_trust_refusal(&self) -> Option<String> {
        let service = &self.service.host;
        let in_process = std::iter::once(service)
            .chain(self.hosts.keys())
            .find(|host| !self.remote(host));
        if let Some(host) = in_process {
            return Some(format!(
                "yardd runs host {host}'s jobs as its own children, which makes them admin: \
                 give it a worker_token"
            ));
        }
        if self.identity.enforce != Enforce::On {
            return Some("[identity] enforce is not \"on\"".to_string());
        }
        None
    }
}

/// The config as the table deserializes, with `[roles]`'s two settings
/// read out first. Its own frame, so `parse_with`'s holds one `Config`
/// rather than one per arm.
#[inline(never)]
fn deserialize(
    text: &str,
    mut table: toml::Table,
    as_written: bool,
) -> Result<(Config, Standup, bool), toml::de::Error> {
    Ok(match standup_keys(&mut table)? {
        // As written, so an error names its line.
        None if as_written => (toml::from_str(text)?, Standup::default(), false),
        None => (
            toml::Value::Table(table).try_into()?,
            Standup::default(),
            false,
        ),
        Some((standup, given)) => (toml::Value::Table(table).try_into()?, standup, given),
    })
}

impl Config {
    /// The roles: the keys of `[roles]` in the order the file gives them,
    /// then the [`DEFAULT_ROLES`] it leaves out, which stay roles. The names
    /// `yard status --role` takes and the console lists; the order is the
    /// "config order" of `docs/design/parks.md` section 2.
    pub fn role_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = Vec::new();
        if let Some(roles) = &self.roles {
            let listed = self
                .role_order
                .iter()
                .map(String::as_str)
                .filter(|name| roles.contains_key(*name));
            // A role added after parsing, as tests do, comes after the file's.
            let added = roles.keys().map(String::as_str);
            for name in listed.chain(added) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        for name in DEFAULT_ROLES {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }

    /// Who takes each park, from the roles' `parks` lists and grants.
    pub fn park_routing(&self) -> crate::store::ParkRouting {
        let roles: Vec<String> = self.role_names().into_iter().map(String::from).collect();
        let mut parks = BTreeMap::new();
        let mut workflows = Vec::new();
        for name in &roles {
            for reason in self.role(name).parks {
                parks.insert(reason, name.clone());
            }
            if self
                .grants(name)
                .is_some_and(|grants| grants.contains(&Grant::Workflows))
            {
                workflows.push(name.clone());
            }
        }
        crate::store::ParkRouting {
            unbudgeted: self.unbudgeted_roles(),
            budgeted: self
                .roles
                .iter()
                .flatten()
                .filter(|(_, role)| role.max_tokens_per_day.is_some())
                .map(|(name, _)| name.clone())
                .collect(),
            starting: self
                .roles
                .iter()
                .flatten()
                .filter(|(_, role)| role.activations)
                .map(|(name, _)| name.clone())
                .collect(),
            triage: self.triage().to_string(),
            repo_triage: self
                .repos
                .iter()
                .map(|(name, repo)| (name.clone(), repo.import.triage.clone()))
                .collect(),
            roles,
            parks,
            workflows,
            unknown_filer: self.tickets.unknown_filer.clone(),
            yardd_replies_to: self
                .console
                .as_ref()
                .and_then(|console| console.yardd_replies_to.clone()),
            alerts: self.alerts.clone(),
            workflow_diff_max_lines: self
                .console
                .as_ref()
                .map_or(DEFAULT_WORKFLOW_DIFF_MAX_LINES, |console| {
                    console.workflow_diff_max_lines
                }),
            activating: self
                .activating_roles()
                .into_iter()
                .map(|(name, role)| {
                    let activating = crate::store::Activating {
                        wake_on: role.wake_on.clone(),
                        max_parallel: role.max_parallel,
                        max_minutes: role.activation_max_minutes,
                        max_tokens_per_day: role.max_tokens_per_day,
                        improve_every_hours: role.improve_every_hours,
                        always_max_bytes: role.lessons_always_max_bytes,
                    };
                    (name.to_string(), activating)
                })
                .collect(),
            attach_stale_secs: self
                .roles
                .iter()
                .flatten()
                .map(|(name, role)| (name.clone(), role.attach_stale_secs))
                .collect(),
            charters: self
                .roles
                .iter()
                .flatten()
                .filter_map(|(name, role)| Some((name.clone(), role.charter.clone()?)))
                .collect(),
            standup: self.standup.clone(),
        }
    }

    /// The roles `yardd` starts activations for: a `[roles.<name>]` table
    /// with `activations` on, a charter and a model. A table without a
    /// charter or model cannot build a brief or start a job, so it stays a
    /// long session.
    pub fn activating_roles(&self) -> Vec<(&str, &Role)> {
        self.roles
            .iter()
            .flatten()
            .filter(|(_, role)| role.activations && role.charter.is_some() && role.model.is_some())
            .map(|(name, role)| (name.as_str(), role))
            .collect()
    }

    /// The roles with a `[roles.<name>]` table, `activations` on and no
    /// `max_tokens_per_day`: a role's tag of one is refused, and a role's
    /// post to one starts no activation.
    pub fn unbudgeted_roles(&self) -> Vec<String> {
        let tables = self.roles.iter().flatten();
        tables
            .filter(|(_, role)| role.activations && role.max_tokens_per_day.is_none())
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// What a load warns about without failing: each activating role with
    /// no `max_tokens_per_day`.
    pub fn warnings(&self) -> Vec<String> {
        self.unbudgeted_roles()
            .into_iter()
            .map(|name| {
                format!(
                    "role {name} has activations on and no max_tokens_per_day: \
                     a role's tag of it is refused and a role's post to it starts \
                     nothing until [roles.{name}] sets one"
                )
            })
            .collect()
    }

    /// What a load from a file warns about until each role's table is
    /// moved: one line per `[roles.<name>]` table in the config file, naming
    /// the role and the file it moves to (`docs/design/roles.md`, Amendment
    /// 2026-12-09). None for a config parsed from text.
    pub fn move_warnings(&self) -> Vec<String> {
        if self.source.is_none() {
            return Vec::new();
        }
        self.roles
            .iter()
            .flatten()
            .map(|(name, _)| name)
            .filter(|name| !self.role_files.contains_key(*name))
            .map(|name| {
                format!(
                    "role {name}'s table is in the config file: move it to \
                     {ROLES_DIR}/{name}.toml (deploy/INSTALL.md, \"Moving a role to roles.d\")"
                )
            })
            .collect()
    }

    /// What an upload may be: `[console]`'s file settings, or their
    /// defaults with no console, and the floor of the disk `files/` is on:
    /// the `[[disks]]` entry, of a host that runs in `yardd` (no
    /// `worker_token`), whose path holds the database, else the lanes disk's
    /// floor. A worker host's disks are another machine's.
    pub fn file_limits(&self) -> crate::store::FileLimits {
        let dir = self.database.parent().unwrap_or(Path::new(""));
        let floor_gb = self
            .hosts
            .values()
            .filter(|host| host.worker_token.is_none())
            .flat_map(|host| &host.disks)
            .filter(|disk| dir.starts_with(&disk.path))
            .max_by_key(|disk| disk.path.components().count())
            .map_or(crate::gauges::LANES_DISK_MIN_FREE_GB, |disk| {
                disk.min_free_gb
            });
        let defaults = crate::store::FileLimits {
            floor_bytes: floor_gb * 1_000_000_000,
            ..Default::default()
        };
        match &self.console {
            Some(console) => crate::store::FileLimits {
                max_bytes: console.file_max_bytes,
                max_total: console.files_max_total_bytes,
                kinds: console.file_kinds.iter().copied().collect(),
                ..defaults
            },
            None => defaults,
        }
    }

    /// `[console] file_script_hosts`, or its default with no console.
    pub fn file_script_hosts(&self) -> Vec<String> {
        self.console
            .as_ref()
            .map_or_else(file_script_hosts, |console| {
                console.file_script_hosts.clone()
            })
    }

    /// `[console] triage`, or `surveyor` with no console.
    pub fn triage(&self) -> &str {
        self.console
            .as_ref()
            .map_or(DEFAULT_TRIAGE, |console| console.triage.as_str())
    }

    /// `[console] summary_reserve_tokens` and `max_summary_tokens_per_day`,
    /// or their defaults with no console.
    pub fn summary_limits(&self) -> crate::store::SummaryLimits {
        match &self.console {
            Some(console) => crate::store::SummaryLimits {
                reserve: console.summary_reserve_tokens,
                per_day: console.max_summary_tokens_per_day,
            },
            None => crate::store::SummaryLimits {
                reserve: summary_reserve_tokens(),
                per_day: max_summary_tokens_per_day(),
            },
        }
    }

    /// `[console] quota_warn_pct`, or its default with no console.
    pub fn quota_warn_pct(&self) -> u32 {
        self.console
            .as_ref()
            .map_or(DEFAULT_QUOTA_WARN_PCT, |console| console.quota_warn_pct)
    }

    /// `[console] silent_minutes`, or its default with no console.
    pub fn silent_minutes(&self) -> u32 {
        self.console
            .as_ref()
            .map_or(DEFAULT_SILENT_MINUTES, |console| console.silent_minutes)
    }

    /// `[console] stuck_minutes`, or its default with no console.
    pub fn stuck_minutes(&self) -> u32 {
        self.console
            .as_ref()
            .map_or(DEFAULT_STUCK_MINUTES, |console| console.stuck_minutes)
    }

    /// `[console] start_command`, or none.
    pub fn start_command(&self) -> Option<&str> {
        self.console
            .as_ref()
            .and_then(|console| console.start_command.as_deref())
    }

    /// `[console] idle_close_days`, or its default with no console.
    pub fn idle_close_days(&self) -> u32 {
        self.console
            .as_ref()
            .map_or_else(idle_close_days, |console| console.idle_close_days)
    }

    /// The settings of role `name`: its table, or the defaults.
    pub fn role(&self, name: &str) -> Role {
        let table = self.roles.as_ref().and_then(|roles| roles.get(name));
        table.cloned().unwrap_or_default()
    }

    /// The grants of role `name`: a built-in's defaults plus its `may` and
    /// less its `may_not`, or a configured role's `may`. None for a name
    /// that is neither a built-in nor a `[roles.<name>]` table: no role.
    pub fn grants(&self, name: &str) -> Option<BTreeSet<Grant>> {
        let table = self.roles.as_ref().and_then(|roles| roles.get(name));
        if table.is_none() && !DEFAULT_ROLES.contains(&name) {
            return None;
        }
        let role = table.cloned().unwrap_or_default();
        let mut grants: BTreeSet<Grant> = Grant::defaults(name).iter().copied().collect();
        grants.extend(role.may);
        for grant in role.may_not {
            grants.remove(&grant);
        }
        Some(grants)
    }

    /// Read and check the config file.
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        Ok(Config::load_with_file(path)?.0)
    }

    /// [`Config::load`], with the file's keys as it read them: a reload
    /// names the keys that changed from them (`docs/design/settings.md`).
    pub fn load_with_file(path: &Path) -> Result<(Config, toml::Table), ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        // Absolute, so git and the conductor, run from other dirs, agree.
        let absolute = std::path::absolute(path).map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        let base = absolute.parent().unwrap_or(Path::new("/"));
        let (text, role_files) = with_role_files(&text, path, &base.join(ROLES_DIR))?;
        let mut config = Config::parse(&text, base).map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source: Box::new(source),
        })?;
        config.templates = crate::templates::Templates::load(
            config.jobs.templates.as_deref(),
            &base.join("templates"),
            config.repos.iter().map(|(name, repo)| {
                (
                    name.as_str(),
                    repo.ticket_template.as_deref(),
                    repo.pr_template.as_deref(),
                )
            }),
        )
        .map_err(|message| ConfigError::Template {
            path: path.to_path_buf(),
            message,
        })?;
        config.source = Some(absolute);
        config.role_files = role_files;
        for warning in config.warnings().into_iter().chain(config.move_warnings()) {
            eprintln!("yard: config {}: {warning}", path.display());
        }
        // It parsed as a config, so it parses as a table.
        let file = text.parse::<toml::Table>().unwrap_or_default();
        Ok((config, file))
    }

    /// The pipelines of `repo`'s tickets: its `pipeline` over what config
    /// loaded. A repo config does not name runs the defaults.
    pub fn repo_pipelines(&self, repo: &str) -> crate::conductor::pipeline_load::RepoPipelines {
        crate::conductor::pipeline_load::RepoPipelines {
            loaded: self.pipelines.clone(),
            setting: self.repos.get(repo).and_then(|repo| repo.pipeline.clone()),
        }
    }

    /// The shape of `ticket` on its repo's pipeline for its kind.
    pub fn shape(&self, ticket: &crate::store::Ticket) -> crate::conductor::Shape {
        crate::conductor::Shape::from(ticket)
            .on(self.repo_pipelines(&ticket.repo).for_kind(ticket.kind))
            .under(self.limits)
    }

    /// Each repo's `milestones`, for the one read that seeds the store's
    /// `milestones` table (`Store::seed_milestones`).
    pub fn milestones(&self) -> crate::store::Milestones {
        self.repos
            .iter()
            .map(|(name, repo)| (name.clone(), repo.milestones.clone()))
            .collect()
    }

    /// Parse config text, reading relative paths against `base`.
    pub fn parse(text: &str, base: &Path) -> Result<Config, toml::de::Error> {
        Config::parse_with(text, base, &[])
    }

    /// Parse config text with `sets` applied over it, each a key's path and
    /// the TOML value put there, and check the whole as a load does
    /// (`docs/design/settings.md`).
    #[allow(clippy::large_stack_frames)] // t-350 and the dispatch_stop_after check grew `Config` and the frame past the lint; a load runs it once
    pub fn parse_with(
        text: &str,
        base: &Path,
        sets: &[(Vec<String>, toml::Value)],
    ) -> Result<Config, toml::de::Error> {
        let mut table: toml::Table = toml::from_str(text)?;
        for (path, value) in sets {
            put(&mut table, path, value.clone()).map_err(serde::de::Error::custom)?;
        }
        // `[roles]` holds two settings beside the roles' tables: read them
        // out first, so the rest deserializes as the role tables it is.
        let (mut config, standup, chair_given) = deserialize(text, table, sets.is_empty())?;
        config.file = std::sync::Arc::new((text.to_string(), base.to_path_buf()));
        config.standup = standup;
        if config.jobs.path.is_empty() {
            return Err(serde::de::Error::custom(no_jobs_path("[jobs] path")));
        }
        config.host_order = table_order(text, "hosts")?;
        config.pipelines = crate::conductor::pipeline_load::load(text)
            .map_err(|faults| serde::de::Error::custom(faults.join("\n")))?;
        let refused: Vec<String> = config
            .repos
            .iter()
            .filter_map(|(name, repo)| Some((name, repo.pipeline.as_ref()?)))
            .flat_map(|(name, setting)| config.pipelines.refuse_choice(name, setting))
            .collect();
        if !refused.is_empty() {
            return Err(serde::de::Error::custom(refused.join("\n")));
        }
        for (name, repo) in &config.repos {
            repo.import.check().map_err(|error| {
                serde::de::Error::custom(format!("[repos.{name:?}.import] {error}"))
            })?;
            if let Some(hold) = &repo.release_hold {
                hold.check().map_err(|error| {
                    serde::de::Error::custom(format!("[repos.{name:?}.release_hold] {error}"))
                })?;
            }
            repo.pull_requests.check().map_err(|error| {
                serde::de::Error::custom(format!("[repos.{name:?}.pull_requests] {error}"))
            })?;
            if let Some(second) = &repo.second_review {
                second.check().map_err(|error| {
                    serde::de::Error::custom(format!("[repos.{name:?}.second_review] {error}"))
                })?;
            }
            if let Some(patterns) = &repo.failed_test_pattern {
                patterns.compile().map_err(|error| {
                    serde::de::Error::custom(format!("[repos.{name:?}] {error}"))
                })?;
            }
            if let Some(pattern) = &repo.running_test_pattern {
                crate::ports::github::FailedTestPattern::for_key("running_test_pattern", pattern)
                    .map_err(|error| {
                        serde::de::Error::custom(format!("[repos.{name:?}] {error}"))
                    })?;
            }
            // A report is a path inside the checkout: none outside it is read.
            if let Some(report) = &repo.test_report {
                let path = Path::new(report);
                let outside = path.is_absolute()
                    || path
                        .components()
                        .any(|c| c == std::path::Component::ParentDir);
                if report.trim().is_empty() || outside {
                    return Err(serde::de::Error::custom(format!(
                        "[repos.{name:?}] test_report {report:?} is not a path inside the worktree"
                    )));
                }
            }
        }
        config.role_order = table_order(text, "roles")?;
        config
            .role_order
            .retain(|name| !STANDUP_KEYS.contains(&name.as_str()));
        // A chair named must be a configured role (roles.md section 4).
        if chair_given
            && !config
                .roles
                .iter()
                .flatten()
                .any(|(name, _)| *name == config.standup.chair)
        {
            return Err(serde::de::Error::custom(format!(
                "[roles] standup_chair {:?} is not a configured role: name one with a \
                 [roles.<name>] table",
                config.standup.chair
            )));
        }
        // With two moved roles a stand-up runs, and its chair must be one of
        // them: else each stand-up would close with no chair's turn, measure
        // or summary, whether the chair was named or left to its default.
        let moved = config.activating_roles();
        if moved.len() >= 2 && !moved.iter().any(|(name, _)| *name == config.standup.chair) {
            return Err(serde::de::Error::custom(format!(
                "[roles] standup_chair {:?} is not one of the {} roles that start activations: \
                 name one of them with standup_chair",
                config.standup.chair,
                moved.len()
            )));
        }
        // The wait counts toward the activation's timeout, so it must fit in
        // every role's (harness.md, Amendment 2026-12-05).
        let wait = config.owner.permission_wait_secs;
        if wait == 0 {
            return Err(serde::de::Error::custom(
                "[owner] permission_wait_secs must be at least 1",
            ));
        }
        for (name, role) in config.roles.iter().flatten() {
            if wait > role.activation_max_minutes * 60 {
                return Err(serde::de::Error::custom(format!(
                    "[owner] permission_wait_secs {wait} is above role {name}'s activation \
                     timeout of {} minutes: a permission wait counts toward it",
                    role.activation_max_minutes
                )));
            }
        }
        let resolve = |path: &mut PathBuf| *path = base.join(&*path);
        let jobs = &mut config.jobs;
        for path in [
            &mut config.database,
            &mut config.clones,
            &mut config.worktrees,
            &mut jobs.state,
            &mut jobs.briefs,
            &mut jobs.check_tmp,
            &mut config.service.socket,
            &mut config.service.backup_dir,
        ] {
            resolve(path);
        }
        for (table, app) in [
            ("agents", &mut config.github.agents),
            ("reviewer", &mut config.github.reviewer),
        ] {
            match (&mut app.key_path, &app.key_credential) {
                (Some(path), None) => resolve(path),
                (None, Some(name))
                    if !name.is_empty() && Path::new(name).file_name() == Some(name.as_ref()) => {}
                (None, Some(name)) => {
                    return Err(serde::de::Error::custom(format!(
                        "[github.{table}] key_credential {name:?} is not a file name"
                    )));
                }
                _ => {
                    return Err(serde::de::Error::custom(format!(
                        "[github.{table}]: set exactly one of key_path and key_credential"
                    )));
                }
            }
        }
        for host in config.hosts.values_mut() {
            if let Some(token) = &mut host.worker_token {
                resolve(token);
            }
            for disk in &mut host.disks {
                resolve(&mut disk.path);
            }
        }
        if let Some(name) = config
            .roles
            .iter()
            .flatten()
            .map(|(name, _)| name)
            .find(|name| {
                name.is_empty()
                    || name.len() > MAX_NAME_BYTES
                    || RESERVED_NAMES.contains(&name.as_str())
                    || !name.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'
                    })
            })
        {
            return Err(serde::de::Error::custom(format!(
                "[roles.{name:?}]: a role name is lowercase letters, digits, - and _, \
                 at most {MAX_NAME_BYTES} bytes, and not owner, admin, all or yardd"
            )));
        }
        if let Some(repo) = config.repos.keys().find(|repo| repo.len() > MAX_REPO_BYTES) {
            return Err(serde::de::Error::custom(format!(
                "[repos.{repo:?}]: a repo name is at most {MAX_REPO_BYTES} bytes"
            )));
        }
        if let Some(path) = &mut config.jobs.templates {
            resolve(path);
        }
        for repo in config.repos.values_mut() {
            for path in [
                &mut repo.ticket_template,
                &mut repo.pr_template,
                &mut repo.briefs,
            ]
            .into_iter()
            .flatten()
            {
                resolve(path);
            }
        }
        for (name, role) in config.roles.iter_mut().flatten() {
            if let Some(path) = &mut role.charter {
                resolve(path);
            }
            role.check(name).map_err(serde::de::Error::custom)?;
        }
        config
            .models
            .check_families()
            .map_err(serde::de::Error::custom)?;
        let mut pooled = BTreeSet::new();
        if let Some(twice) = config
            .models
            .pool
            .iter()
            .find(|entry| !pooled.insert(entry.model.as_str()))
        {
            return Err(serde::de::Error::custom(format!(
                "[[models.pool]] lists model {:?} twice: a pool row is a model's one entry",
                twice.model
            )));
        }
        config.quota.check().map_err(serde::de::Error::custom)?;
        for pattern in &config.session_log.remove {
            regex::Regex::new(pattern).map_err(|error| {
                serde::de::Error::custom(format!("[session_log] remove {pattern:?}: {error}"))
            })?;
        }
        if !(MIN_MERGE_LOCK_LEASE_SECS..=600).contains(&config.merge_lock_lease_secs) {
            return Err(serde::de::Error::custom(format!(
                "merge_lock_lease_secs is {}: it is from {MIN_MERGE_LOCK_LEASE_SECS} to 600",
                config.merge_lock_lease_secs
            )));
        }
        if !(2..=50).contains(&config.dispatch_stop_after) {
            return Err(serde::de::Error::custom(format!(
                "dispatch_stop_after is {}: it is from 2 to 50",
                config.dispatch_stop_after
            )));
        }
        if !(1..=90).contains(&config.store.wait_days) {
            return Err(serde::de::Error::custom(format!(
                "[store] wait_days is {}: it is from 1 to 90",
                config.store.wait_days
            )));
        }
        if config.store.github_call_days == 0 {
            return Err(serde::de::Error::custom(
                "[store] github_call_days is 0: it is at least 1",
            ));
        }
        if config.service.backup_retry_secs == 0 {
            return Err(serde::de::Error::custom(
                "[service] backup_retry_secs is 0: it is at least 1, or a failed backup \
                 is tried again every tick",
            ));
        }
        if config.owner.once_days == 0 {
            return Err(serde::de::Error::custom(
                "[owner] once_days is 0: it is at least 1",
            ));
        }
        if config.parks.stale_hours == 0 {
            return Err(serde::de::Error::custom(
                "[parks] stale_hours is 0: it is at least 1",
            ));
        }
        if config.parks.absent_minutes == 0 {
            return Err(serde::de::Error::custom(
                "[parks] absent_minutes is 0: it is at least 1",
            ));
        }
        let mut listed: BTreeMap<&str, &str> = BTreeMap::new();
        for (name, role) in config.roles.iter().flatten() {
            for reason in &role.parks {
                if let Some(first) = listed.insert(reason, name) {
                    return Err(serde::de::Error::custom(format!(
                        "park reason {reason} is in the parks of both [roles.{first}] and \
                         [roles.{name}]: a reason has one taker"
                    )));
                }
            }
        }
        if config.service.worker_listen.is_none()
            && let Some((name, _)) = config
                .hosts
                .iter()
                .find(|(_, host)| host.worker_token.is_some())
        {
            return Err(serde::de::Error::custom(format!(
                "host {name} has a worker_token but [service] worker_listen is missing: \
                 its worker has nowhere to connect"
            )));
        }
        let in_process = config
            .hosts
            .get(&config.service.host)
            .is_none_or(|host| host.worker_token.is_none());
        // A worker rotates its token with fewer than 7 days left: a token of
        // under 14 would rotate within a week of each rotate.
        if config.identity.worker_token_days < MIN_WORKER_TOKEN_DAYS {
            return Err(serde::de::Error::custom(format!(
                "[identity] worker_token_days = {} is under {MIN_WORKER_TOKEN_DAYS}: a worker \
                 rotates its token with 7 days left",
                config.identity.worker_token_days
            )));
        }
        if config.identity.enforce == Enforce::On && in_process {
            return Err(serde::de::Error::custom(format!(
                "[identity] enforce = \"on\" while yardd runs jobs and checks as its own \
                 children, which makes them admin: give host {} a worker_token, or use \
                 \"off\" or \"warn\"",
                config.service.host
            )));
        }
        if let Some(path) = &mut config.client.token_file {
            resolve(path);
        }
        if let Some(tools) = &config.tools {
            if !config.repos.contains_key(&tools.repo) {
                return Err(serde::de::Error::custom(format!(
                    "[tools] repo {:?} is not one of [repos]",
                    tools.repo
                )));
            }
            if let Some(role) = tools
                .notify
                .iter()
                .flatten()
                .find(|role| !config.role_names().contains(&role.as_str()))
            {
                return Err(serde::de::Error::custom(format!(
                    "[tools] notify names {role:?}, which is not a configured role"
                )));
            }
            if tools.forbid.iter().any(String::is_empty) {
                return Err(serde::de::Error::custom(
                    "[tools] forbid holds an empty string, which every file holds",
                ));
            }
        }
        config.check_harnesses().map_err(serde::de::Error::custom)?;
        for (key, secs) in [
            ("idle_secs", config.jobs.idle_secs),
            ("tool_idle_secs", config.jobs.tool_idle_secs),
        ] {
            if secs == 0 {
                return Err(serde::de::Error::custom(format!(
                    "[jobs] {key} is 0: it is at least 1"
                )));
            }
        }
        if !config.role_names().contains(&config.triage()) {
            return Err(serde::de::Error::custom(format!(
                "[console] triage {:?} is not a configured role",
                config.triage()
            )));
        }
        let bytes = config.role(config.triage()).subject_max_bytes;
        if bytes < MIN_TRIAGE_SUBJECT_BYTES {
            return Err(serde::de::Error::custom(format!(
                "[roles.{}] subject_max_bytes is {bytes}, less than the \
                 {MIN_TRIAGE_SUBJECT_BYTES} bytes the triage role's subject needs for its \
                 instructions and the roles' charters",
                config.triage()
            )));
        }
        for (key, role) in config.alerts.roles() {
            if !config.role_names().contains(&role) {
                return Err(serde::de::Error::custom(format!(
                    "[alerts] {key} = {role:?} names no configured role"
                )));
            }
        }
        if config.alerts.owner_after_minutes == 0 {
            return Err(serde::de::Error::custom(
                "[alerts] owner_after_minutes is 0: it is at least 1",
            ));
        }
        if let Some(console) = &config.console {
            if let Some(role) = &console.yardd_replies_to
                && !config.role_names().contains(&role.as_str())
            {
                return Err(serde::de::Error::custom(format!(
                    "[console] yardd_replies_to = {role:?} names no configured role"
                )));
            }
            if console.workflow_diff_max_lines < 20 {
                return Err(serde::de::Error::custom(format!(
                    "[console] workflow_diff_max_lines is {}: it is at least 20",
                    console.workflow_diff_max_lines
                )));
            }
            if !(1..=100).contains(&console.quota_warn_pct) {
                return Err(serde::de::Error::custom(format!(
                    "[console] quota_warn_pct is {}: it is 1 to 100",
                    console.quota_warn_pct
                )));
            }
            if !SILENT_MINUTES.contains(&console.silent_minutes) {
                return Err(serde::de::Error::custom(format!(
                    "[console] silent_minutes is {}: it is {} to {}",
                    console.silent_minutes,
                    SILENT_MINUTES.start(),
                    SILENT_MINUTES.end()
                )));
            }
            if console.stuck_minutes < limits::MIN_STUCK_MINUTES {
                return Err(serde::de::Error::custom(format!(
                    "[console] stuck_minutes is {}: it is at least {}",
                    console.stuck_minutes,
                    limits::MIN_STUCK_MINUTES
                )));
            }
        }
        config.limits.check().map_err(serde::de::Error::custom)?;
        // A fallback title is a word and `…`, so a limit under 2 cannot hold
        // one (`docs/design/descriptions.md`, section 7).
        if config.tickets.title_max < 2 {
            return Err(serde::de::Error::custom(format!(
                "[tickets] title_max is {}: it is at least 2",
                config.tickets.title_max
            )));
        }
        let filer = &config.tickets.unknown_filer;
        if filer.is_empty() {
            return Err(serde::de::Error::custom(
                "[tickets] unknown_filer is required: name the role that hears of tickets \
                 whose filer is not a role",
            ));
        }
        if !config.role_names().contains(&filer.as_str()) {
            return Err(serde::de::Error::custom(format!(
                "[tickets] unknown_filer = {filer:?} names no configured role"
            )));
        }
        // The note is a post to this name, and a post's addressee starts
        // with a letter.
        if !filer.starts_with(|c: char| c.is_ascii_lowercase()) {
            return Err(serde::de::Error::custom(format!(
                "[tickets] unknown_filer = {filer:?} cannot be written to: a role that \
                 hears of tickets starts with a lowercase letter"
            )));
        }
        Ok(config)
    }

    pub fn lease(&self) -> Duration {
        self.lease_override
            .unwrap_or(Duration::from_secs(self.lease_secs))
    }

    pub fn merge_lock_lease(&self) -> Duration {
        Duration::from_secs(self.merge_lock_lease_secs)
    }

    /// The roles a tools deploy's note and alerts go to: `[tools] notify`,
    /// else every role.
    pub fn tools_notify(&self) -> Vec<String> {
        match self.tools.as_ref().and_then(|tools| tools.notify.clone()) {
            Some(roles) => roles,
            None => self.role_names().into_iter().map(str::to_string).collect(),
        }
    }

    /// The harness that serves `model`, by name.
    pub fn harness_for(&self, model: &str) -> Option<(&str, &Harness)> {
        self.harness
            .iter()
            .find(|(_, harness)| harness.serves(model))
            .map(|(name, harness)| (name.as_str(), harness))
    }

    /// The names of every model the file holds, in `[models]` and in the
    /// roles' lists: the pool a stored model list may name from
    /// (`docs/design/settings.md`, "`yard set`").
    pub fn model_pool(&self) -> std::collections::BTreeSet<String> {
        let roles = self
            .roles
            .iter()
            .flatten()
            .filter_map(|(_, role)| role.model.as_ref());
        self.models
            .steps()
            .into_iter()
            .map(|(_, step)| step)
            .chain(roles)
            .flat_map(|step| Tier::ALL.iter().flat_map(|tier| step.get(*tier)))
            .map(|entry| entry.model.clone())
            .collect()
    }

    /// The entry named `model` that `[models]` lists or `[[models.pool]]`
    /// holds, the pool's first: what `yard role add --model` puts in a new
    /// role's `model` (`docs/design/roles.md`, Amendment 2026-12-09).
    pub fn model_entry(&self, model: &str) -> Option<Model> {
        let steps = self.models.steps();
        let listed = steps
            .iter()
            .flat_map(|(_, step)| Tier::ALL.iter().flat_map(|tier| step.get(*tier)));
        self.models
            .pool
            .iter()
            .chain(listed)
            .find(|entry| entry.model == model)
            .cloned()
    }

    /// Every model of every list, `[models]` and the roles', is served by
    /// exactly one harness, and every harness is one yard can drive.
    fn check_harnesses(&self) -> Result<(), String> {
        for name in self.harness.keys() {
            if harness::Driver::named(name).is_none() {
                return Err(format!(
                    "[harness.{name}]: yard has no driver for harness {name:?} (it drives {})",
                    harness::Driver::NAMES.join(", ")
                ));
            }
        }
        let steps = self
            .models
            .steps()
            .into_iter()
            .map(|(step, list)| (format!("[models] {step}"), list));
        let roles = self.roles.iter().flatten().filter_map(|(name, role)| {
            Some((format!("[roles.{name}] model"), role.model.as_ref()?))
        });
        for (place, step) in steps.chain(roles) {
            for entry in Tier::ALL.iter().flat_map(|tier| step.get(*tier)) {
                let model = entry.model.as_str();
                let serving: Vec<&str> = self
                    .harness
                    .iter()
                    .filter(|(_, harness)| harness.serves(model))
                    .map(|(name, _)| name.as_str())
                    .collect();
                match serving[..] {
                    [] => {
                        return Err(format!(
                            "{place}: model {model:?} is served by no harness: add it, or a \
                             prefix of it, to the models of a [harness.<name>]"
                        ));
                    }
                    [_] => {}
                    [first, second, ..] => {
                        return Err(format!(
                            "model {model:?} matches the models of both [harness.{first}] \
                             and [harness.{second}]: a model is served by one harness"
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn check_timeout(&self) -> Duration {
        Duration::from_secs(self.jobs.check_timeout_secs)
    }

    /// The briefs a job of a ticket in `repo` reads: `[jobs] briefs`, with
    /// the repo's own `briefs` over it, file by file (repos.md, "A repo's
    /// own briefs"). A repo not configured reads `[jobs] briefs` alone.
    pub fn briefs_for(&self, repo: &str) -> crate::briefs::Briefs {
        let own = self.repos.get(repo).and_then(|repo| repo.briefs.as_deref());
        crate::briefs::Briefs::new(&self.jobs.briefs, own)
    }

    /// `repo`'s check timeout, or the global one.
    pub fn repo_check_timeout(&self, repo: &Repo) -> Duration {
        repo.check_timeout_secs
            .map_or_else(|| self.check_timeout(), Duration::from_secs)
    }

    /// `repo`'s base-run timeout, or its check timeout.
    pub fn repo_base_timeout(&self, repo: &Repo) -> Duration {
        repo.base_timeout_secs
            .map_or_else(|| self.repo_check_timeout(repo), Duration::from_secs)
    }

    /// `repo`'s check environment names, or the global ones.
    pub fn repo_check_env(&self, repo: &Repo) -> Vec<String> {
        repo.check_env
            .clone()
            .unwrap_or_else(|| self.jobs.check_env.clone())
    }

    pub fn job_timeout(&self) -> Duration {
        Duration::from_secs(self.jobs.job_timeout_secs)
    }
}

/// The keys of `[hosts]` or `[roles]`, in the order the file gives them.
/// Read as key spans, so a comment on a header or any valid TOML spelling of
/// the key does not change the order.
fn table_order(text: &str, table: &str) -> Result<Vec<String>, toml::de::Error> {
    type Keys = BTreeMap<toml::Spanned<String>, serde::de::IgnoredAny>;
    #[derive(Deserialize)]
    struct Tables {
        #[serde(default)]
        hosts: Keys,
        #[serde(default)]
        roles: Keys,
    }
    let tables: Tables = toml::from_str(text)?;
    let mut keys: Vec<_> = match table {
        "hosts" => tables.hosts,
        _ => tables.roles,
    }
    .into_keys()
    .collect();
    keys.sort_by_key(|key| key.span().start);
    Ok(keys.into_iter().map(toml::Spanned::into_inner).collect())
}

#[cfg(test)]
pub(crate) mod testing {
    /// The example config, `yard.example.toml`, with `database` as its
    /// database.
    pub(crate) fn text(database: &str) -> String {
        // A single-host config: the example is the box's, with a worker.
        let example = include_str!("../yard.example.toml")
            .replace("worker_token = \"keys/lane-host.token\"\n", "")
            .replace("worker_listen = \"100.64.0.1:7879\"\n", "");
        example.replacen(
            "database = \"yard.db\"",
            &format!("database = \"{database}\""),
            1,
        )
    }
}

#[cfg(test)]
mod cpu_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// `[roles] standup_chair` and `standup_wait_minutes` sit beside the
    /// roles' tables; a chair that is not a configured role fails the load
    /// (roles.md section 4).
    #[test]
    fn the_standup_keys_load_and_a_chair_that_is_not_a_configured_role_fails() {
        let dir = Path::new("/tmp");
        let with = |roles: &str| format!("{}\n{roles}", testing::text("yard.db"));
        let config = Config::parse(
            &with(
                "[roles]\nstandup_chair = \"surveyor\"\nstandup_wait_minutes = 45\n\n\
                 [roles.surveyor]\nmax_parallel = 3\n",
            ),
            dir,
        )
        .unwrap();
        assert_eq!(
            config.standup,
            Standup {
                chair: "surveyor".to_string(),
                wait_minutes: 45
            }
        );
        assert_eq!(config.role("surveyor").max_parallel, 3);
        assert_eq!(config.role_order, ["surveyor"]);
        assert_eq!(config.park_routing().standup.chair, "surveyor");
        // Unset: flywheel chairs, 30 minutes.
        let config = Config::parse(&with("[roles.surveyor]\nmax_parallel = 3\n"), dir).unwrap();
        assert_eq!(config.standup, Standup::default());
        assert_eq!(config.standup.wait_minutes, 30);
        let error = Config::parse(
            &with("[roles]\nstandup_chair = \"nobody\"\n\n[roles.surveyor]\nmax_parallel = 3\n"),
            dir,
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("standup_chair \"nobody\" is not a configured role"),
            "{error}"
        );
        // Two moved roles and a chair that is not one of them: a stand-up
        // would close with no chair's turn, so the load fails.
        let charters = crate::testing::TempDir::new("config-chair", "charter");
        let charter = charters.join("c.md");
        std::fs::write(&charter, "# C\n").unwrap();
        let moved = |name: &str| {
            format!(
                "[roles.{name}]\ncharter = {:?}\n\
                 model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n",
                charter.display().to_string()
            )
        };
        let two = format!("{}\n{}", moved("surveyor"), moved("switchyard"));
        let error = Config::parse(&with(&two), dir).unwrap_err().to_string();
        assert!(error.contains("standup_chair \"flywheel\""), "{error}");
        let chaired = format!("[roles]\nstandup_chair = \"surveyor\"\n\n{two}");
        Config::parse(&with(&chaired), dir).unwrap();
        let error = Config::parse(&with("[roles]\nstandup_wait_minutes = 0\n"), dir)
            .unwrap_err()
            .to_string();
        assert!(error.contains("standup_wait_minutes"), "{error}");
    }

    /// The feed's keys load with their defaults, and a provider's floor
    /// loads; a refresh of 0 seconds fails config load.
    #[test]
    fn the_quota_feed_keys_load() {
        let dir = Path::new("/tmp");
        let base = testing::text("yard.db");
        let config = Config::parse(&base, dir).unwrap();
        assert_eq!(config.quota.feed, None);
        assert_eq!(
            (config.quota.refresh_secs, config.quota.max_age_minutes),
            (60, 30)
        );
        let fed = format!(
            "{base}\n[quota]\nfeed = \"http://127.0.0.1:9/quota\"\nrefresh_secs = 5\n\
             max_age_minutes = 10\n[quota.providers.p1]\nmin_left = 25\n"
        );
        let config = Config::parse(&fed, dir).unwrap();
        assert_eq!(
            config.quota.feed.as_deref(),
            Some("http://127.0.0.1:9/quota")
        );
        assert_eq!(
            (config.quota.refresh_secs, config.quota.max_age_minutes),
            (5, 10)
        );
        assert_eq!(config.quota.providers["p1"].min_left, Some(25));
        let zero = format!("{base}\n[quota]\nrefresh_secs = 0\n");
        let error = Config::parse(&zero, dir).unwrap_err().to_string();
        assert!(error.contains("refresh_secs"), "{error}");
    }

    /// `[owner]`: a permission request waits 600 seconds and five may wait
    /// by default; a wait above a role's activation timeout is refused at
    /// load (harness.md, Amendment 2026-12-05).
    #[test]
    fn owner_permission_settings_default_and_must_fit_the_activation_timeout() {
        let dir = Path::new("/tmp");
        let with = |extra: &str| format!("{}\n{extra}", testing::text("yard.db"));
        let config = Config::parse(&with(""), dir).unwrap();
        assert_eq!(config.owner, OwnerSettings::default());
        assert_eq!(
            (
                config.owner.permission_wait_secs,
                config.owner.permission_open
            ),
            (600, 5)
        );
        let config = Config::parse(
            &with("[owner]\npermission_wait_secs = 120\npermission_open = 2\n"),
            dir,
        )
        .unwrap();
        assert_eq!(config.owner.permission_wait_secs, 120);
        assert_eq!(config.owner.permission_open, 2);
        let error = Config::parse(
            &with(
                "[owner]\npermission_wait_secs = 601\n\n\
                 [roles.surveyor]\nactivation_max_minutes = 10\n",
            ),
            dir,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("permission_wait_secs 601"), "{error}");
        assert!(error.contains("surveyor"), "{error}");
        Config::parse(
            &with(
                "[owner]\npermission_wait_secs = 600\n\n\
                 [roles.surveyor]\nactivation_max_minutes = 10\n",
            ),
            dir,
        )
        .unwrap();
    }

    /// A limit pattern that does not compile fails config load, naming
    /// it; patterns that compile load, with the backoff's default.
    #[test]
    fn a_limit_pattern_that_does_not_compile_fails_config_load() {
        let dir = Path::new("/tmp");
        let good = format!(
            "{}\n[quota]\nlimit_patterns = [\"limit (?P<reset>\\\\d+)\"]\n\
             [quota.providers.p1]\nlimit_patterns = [\"rate limited\"]\n",
            testing::text("yard.db")
        );
        let config = Config::parse(&good, dir).unwrap();
        assert_eq!(config.quota.backoff_minutes, 30);
        assert_eq!(config.quota.limit("p1", "rate limited, sorry"), Some(None));
        assert_eq!(config.quota.limit("p1", "limit 60"), Some(Some(60_000)));
        assert_eq!(config.quota.limit("p2", "rate limited"), None);
        let bad = format!(
            "{}\n[quota.providers.p1]\nlimit_patterns = [\"limit (\"]\n",
            testing::text("yard.db")
        );
        let error = Config::parse(&bad, dir).unwrap_err().to_string();
        assert!(
            error.contains("[quota.providers.p1] limit_patterns"),
            "{error}"
        );
    }

    /// pipeline.md, P7: `[pipeline.<name>]` loads with the config and a
    /// repo picks it with `pipeline`; a repo naming no configured pipeline,
    /// and a pipeline a load rule refuses, fail the load.
    #[test]
    fn a_repo_s_pipeline_loads_from_config_and_a_refused_one_fails_the_load() {
        let dir = Path::new("/tmp");
        let base = testing::text("yard.db");
        let config = Config::parse(&base, dir).unwrap();
        assert!(config.pipelines.pipelines.is_empty());
        let (store, _) = crate::store::testing::store();
        let made = crate::store::testing::ticket(&store, "Work", &[]);
        let ticket = |kind| crate::store::Ticket {
            kind,
            repo: "example/widgets".to_string(),
            ..made.clone()
        };
        assert_eq!(
            config
                .shape(&ticket(crate::store::TicketKind::Task))
                .pipeline
                .name,
            "default"
        );
        let nodes = PIPELINE_LINT;
        let picked = base.replacen(
            "[repos.\"example/widgets\"]\n",
            "[repos.\"example/widgets\"]\npipeline = { bug = \"lint\" }\n",
            1,
        ) + nodes;
        let config = Config::parse(&picked, dir).unwrap();
        assert_eq!(
            config
                .shape(&ticket(crate::store::TicketKind::Bug))
                .pipeline
                .name,
            "lint"
        );
        assert_eq!(
            config
                .shape(&ticket(crate::store::TicketKind::Task))
                .pipeline
                .name,
            "default"
        );
        let unknown = picked.replace("bug = \"lint\"", "bug = \"nope\"");
        let error = Config::parse(&unknown, dir).unwrap_err().to_string();
        assert!(
            error.contains("no [pipeline.nope] is configured"),
            "{error}"
        );
        let refused = picked.replace("findings = \"fix\"", "findings = \"merge\"");
        let error = Config::parse(&refused, dir).unwrap_err().to_string();
        assert!(
            error.contains("only a review's `approved` leads to a merge"),
            "{error}"
        );
    }

    /// A pipeline `lint`: build, a lint command, the check, one review.
    const PIPELINE_LINT: &str = r#"
[pipeline.lint.build]
type = "job"
brief = "build"
done = "lint"

[pipeline.lint.lint]
type = "command"
run = "cargo clippy -- -D warnings"
receipt = true
pass = "check"
fail = "repair"

[pipeline.lint.check]
type = "check"
pass = "publish"
fail = "repair"

[pipeline.lint.repair]
type = "job"
brief = "repair"
limit = { park = 2, reason = "job_failed" }
done = "lint"

[pipeline.lint.publish]
type = "publish"
done = "wait_ci"

[pipeline.lint.wait_ci]
type = "wait_ci"
pass = "review"

[pipeline.lint.review]
type = "review"
kind = "code"
approved = "merge"
findings = "fix"

[pipeline.lint.fix]
type = "job"
brief = "fix"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "lint"

[pipeline.lint.merge]
type = "merge"
"#;

    /// `[session_log]` takes its defaults when absent, its keys when set,
    /// and refuses a `remove` pattern that does not compile.
    #[test]
    fn session_log_keys_load_and_a_bad_pattern_fails() {
        let dir = Path::new("/tmp");
        let config = Config::parse(&testing::text("yard.db"), dir).unwrap();
        assert_eq!(config.session_log, SessionLog::default());
        assert_eq!(config.session_log.keep_days, 90);
        let set = format!(
            "{}\n[session_log]\nkeep_days = 7\nremove = [\"corp-[0-9]+\"]\n\
             tool_input_max_bytes = 100\ntool_result_max_lines = 3\n",
            testing::text("yard.db")
        );
        let config = Config::parse(&set, dir).unwrap();
        let rules = config.session_log.rules();
        assert_eq!(config.session_log.keep_days, 7);
        assert_eq!(rules.remove, ["corp-[0-9]+"]);
        assert_eq!(
            (rules.tool_input_max_bytes, rules.tool_result_max_lines),
            (100, 3)
        );
        let bad = format!(
            "{}\n[session_log]\nremove = [\"(\"]\n",
            testing::text("yard.db")
        );
        let error = Config::parse(&bad, dir).unwrap_err().to_string();
        assert!(error.contains("[session_log] remove"), "{error}");
    }

    /// Every `wake_on` form the example names, its own line included,
    /// parses.
    #[test]
    fn the_example_wake_on_forms_all_parse() {
        let text = testing::text("yard.db");
        let start = text.find("# What else wakes the role").unwrap();
        let end = start + text[start..].find("# wake_on = ").unwrap();
        let end = end + text[end..].find('\n').unwrap();
        let mut forms = 0;
        for word in text[start..end].split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
            let word = word.trim_matches(|c| matches!(c, '"' | '[' | ']' | '.'));
            if !(word.starts_with("ticket:") || word.starts_with("post:")) {
                continue;
            }
            let word = word
                .replace("<id>", "1")
                .replace("<kind>", "question")
                .replace("<reason>", "ci_failed")
                .replace("<ticket>", "1");
            crate::store::WakeOn::parse(&word).unwrap_or_else(|error| panic!("{error}"));
            forms += 1;
        }
        assert!(forms >= 4, "{forms}");
    }

    #[test]
    fn host_order_follows_the_file_whatever_a_header_carries_after_it() {
        let text = testing::text("yard.db").replacen(
            "\n[github]\n",
            "\n[hosts.zed] # primary\nlanes = 1\nbuilds = 1\n\n\
             [hosts.\"far-host\"]   # remote worker\nlanes = 1\nbuilds = 1\n\n[github]\n",
            1,
        );
        let config = Config::parse(&text, Path::new("etc")).unwrap();
        let order: Vec<&str> = config
            .host_order()
            .into_iter()
            .map(|h| h.as_str())
            .collect();
        assert_eq!(order, ["lane-host", "zed", "far-host"]);
    }

    #[test]
    fn the_client_url_is_https_or_http_to_loopback() {
        for good in [
            "https://box.example.ts.net",
            "https://box.example.ts.net/",
            "http://127.0.0.1:7878",
            "http://localhost:7878",
            "http://[::1]:7878",
        ] {
            assert_eq!(check_url(good), Ok(()), "{good}");
        }
        for bad in [
            "http://box.example.ts.net",
            "http://192.0.2.1:7878",
            "http://100.64.0.1",
            "https://",
            "https://user@box.example.ts.net",
            "ftp://box.example.ts.net",
            "box.example.ts.net",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
        let with = |url: &str| {
            let text = testing::text("yard.db").replacen(
                "[client]\n",
                &format!("[client]\nurl = {url:?}\n"),
                1,
            );
            Config::parse(&text, Path::new("etc"))
        };
        let config = with("https://box.example.ts.net").unwrap();
        assert_eq!(
            config.client.url.as_deref(),
            Some("https://box.example.ts.net")
        );
        let error = with("http://192.0.2.1:7878").unwrap_err().to_string();
        assert!(error.contains("[client] url"), "{error}");
        assert_eq!(
            Config::parse(&testing::text("yard.db"), Path::new("etc"))
                .unwrap()
                .client
                .url,
            None
        );
    }

    #[test]
    fn a_full_config_parses_and_relative_paths_follow_the_file() {
        let config = Config::parse(&testing::text("yard.db"), Path::new("etc")).unwrap();
        assert_eq!(config.database, PathBuf::from("etc/yard.db"));
        assert_eq!(config.lease(), Duration::from_secs(7_200));
        let repo = &config.repos["example/widgets"];
        assert_eq!(repo.base_branch, "main");
        assert_eq!(repo.check, "cargo test");
        assert_eq!(repo.check_tests.as_deref(), Some("cargo test -- --exact"));
        assert_eq!(repo.required_checks, ["ci"]);
        assert_eq!(config.clones, PathBuf::from("etc/clones"));
        assert_eq!(config.worktrees, PathBuf::from("etc/worktrees"));
        assert_eq!(
            config.hosts["lane-host"],
            Host {
                lanes: 2,
                builds: 1,
                jobs: None,
                worker_token: None,
                disks: Vec::new(),
                min_avail_mem_pct: 10,
                max_mem_pressure: None,
                max_cpu_pressure: None,
                build_threads: None,
                clear_below_gb: 30,
                send_mid_run: true,
                test_threads: 4,
            }
        );
        assert_eq!(config.github.api, "https://api.github.com");
        assert_eq!(config.github.reviewer.app_id, 2);
        assert_eq!(
            config.github.agents.key_path,
            Some(PathBuf::from("etc/keys/agents.pem"))
        );
        let jobs = &config.jobs;
        assert_eq!(jobs.state, PathBuf::from("etc/jobs"));
        assert_eq!(jobs.briefs, PathBuf::from("etc/briefs"));
        assert_eq!(jobs.check_tmp, PathBuf::from("etc/tmp"));
        assert_eq!(config.check_timeout(), Duration::from_secs(1_800));
        assert_eq!(config.job_timeout(), Duration::from_secs(14_400));
        assert!(jobs.check_env.is_empty());
        assert_eq!(
            config.models.diagnose.get(Tier::Normal)[0]
                .effort
                .as_deref(),
            Some("high")
        );
        assert_eq!(config.models.review.get(Tier::Normal)[0].model, "model-b");
        assert_eq!(config.models.review.get(Tier::Deep)[0].family, "family-b");
        assert_eq!(
            config.models.behaviour.get(Tier::Small)[0].family,
            "family-b"
        );
        assert_eq!(config.models.verify.get(Tier::Deep)[0].model, "model-b");
        assert_eq!(
            repo.deep_paths,
            [
                "yard/src/conductor",
                "yard/src/store",
                "yard/src/service",
                "yard/src/ports"
            ]
        );
        assert_eq!(config.models.questions.get(Tier::Small)[0].model, "model-a");
        assert_eq!(
            config.models.build.get(Tier::Deep)[0].model,
            "model-a-large"
        );
        let service = &config.service;
        assert_eq!(service.socket, PathBuf::from("etc/yardd.sock"));
        assert_eq!(service.host, "lane-host");
        assert_eq!((service.tick_secs, service.wait_secs), (30, 60));
        assert_eq!(service.backup_dir, PathBuf::from("etc/backups"));
        assert_eq!((service.backup_secs, service.backup_keep), (3_600, 24));
        assert_eq!(
            (service.worker_lease_secs, service.host_alert_secs),
            (7_200, 3_600)
        );

        let absolute = Config::parse(&testing::text("/var/yard.db"), Path::new("etc")).unwrap();
        assert_eq!(absolute.database, PathBuf::from("/var/yard.db"));
    }

    #[test]
    fn milestones_still_load_and_a_name_listed_twice_no_longer_fails() {
        let text = testing::text("yard.db");
        let config = Config::parse(&text, Path::new("")).unwrap();
        assert!(config.repos["example/widgets"].milestones.is_empty());

        let line = "ci_start_minutes = 15\n";
        let listed = text.replacen(
            line,
            "ci_start_minutes = 15\nmilestones = [\"v1\", \"v2\", \"v1\"]\n",
            1,
        );
        let config = Config::parse(&listed, Path::new("")).unwrap();
        assert_eq!(config.milestones()["example/widgets"], ["v1", "v2", "v1"]);
    }

    /// Order O10: `red_main_holds_merges` loads, default `true`.
    #[test]
    fn red_main_holds_merges_loads_and_defaults_to_true() {
        let text = testing::text("yard.db");
        let config = Config::parse(&text, Path::new("")).unwrap();
        assert!(config.repos["example/widgets"].red_main_holds_merges);

        let off = text.replacen(
            "main_checks = [\"ci\"]\n",
            "main_checks = [\"ci\"]\nred_main_holds_merges = false\n",
            1,
        );
        assert_ne!(off, text);
        let config = Config::parse(&off, Path::new("")).unwrap();
        assert!(!config.repos["example/widgets"].red_main_holds_merges);
    }

    /// F9: `pull_requests` loads with its defaults, a full table loads, and
    /// `draft` with no `draft_checks` is refused naming the table (D-631-1).
    #[test]
    fn pull_requests_load_and_a_draft_with_no_draft_checks_is_refused() {
        let text = testing::text("yard.db");
        let config = Config::parse(&text, Path::new("")).unwrap();
        assert_eq!(
            config.repos["example/widgets"].pull_requests,
            PullRequests::default()
        );
        let with =
            |table: &str| format!("{text}\n[repos.\"example/widgets\".pull_requests]\n{table}");
        let config = Config::parse(
            &with("draft = true\nlabels = [\"mutants\"]\ndraft_checks = [\"CI (draft)\"]\n"),
            Path::new(""),
        )
        .unwrap();
        assert_eq!(
            config.repos["example/widgets"].pull_requests,
            PullRequests {
                draft: true,
                labels: vec!["mutants".to_string()],
                draft_checks: vec!["CI (draft)".to_string()],
            }
        );
        for (table, names) in [
            ("draft = true\n", "draft_checks"),
            ("draft = true\ndraft_checks = []\n", "draft_checks"),
            ("labels = [\"\"]\n", "labels"),
            ("draft = true\ndraft_checks = [\" \"]\n", "draft_checks"),
            ("ready = true\n", "ready"),
        ] {
            let error = Config::parse(&with(table), Path::new(""))
                .unwrap_err()
                .to_string();
            assert!(error.contains(names), "{table}: {error}");
        }
        // Labels and draft checks alone, with no draft, load: nothing reads
        // the checks, and the labels go on a PR opened ready.
        let config = Config::parse(&with("labels = [\"mutants\"]\n"), Path::new("")).unwrap();
        assert!(!config.repos["example/widgets"].pull_requests.draft);
    }

    #[test]
    fn a_head_is_judged_against_draft_checks_only_while_an_unmarked_draft() {
        let required = vec!["CI".to_string()];
        let draft = PullRequests {
            draft: true,
            labels: Vec::new(),
            draft_checks: vec!["CI (draft)".to_string()],
        };
        assert_eq!(draft.expected(&required, true), ["CI (draft)"]);
        assert_eq!(draft.expected(&required, false), ["CI"]);
        assert_eq!(PullRequests::default().expected(&required, true), ["CI"]);
    }

    /// F5: `second_review` loads with `paths` and `role`; the gate adds the
    /// files the repo's commands name; a bad form names its key.
    #[test]
    fn second_review_loads_and_its_gate_names_the_check_files() {
        let text = testing::text("yard.db");
        let config = Config::parse(&text, Path::new("")).unwrap();
        let repo = &config.repos["example/widgets"];
        assert_eq!(repo.second_review, None);
        assert_eq!(repo.second_review_gate(), None);

        let with =
            |table: &str| format!("{text}\n[repos.\"example/widgets\".second_review]\n{table}");
        let config = Config::parse(
            &with("paths = [\"crates/loop/src/reviewer\", \"scripts/release\"]\nrole = \"surveyor\"\n"),
            Path::new(""),
        )
        .unwrap();
        let mut repo = config.repos["example/widgets"].clone();
        assert_eq!(
            repo.second_review,
            Some(SecondReview {
                paths: vec![
                    "crates/loop/src/reviewer".to_string(),
                    "scripts/release".to_string()
                ],
                role: "surveyor".to_string(),
                check_paths: Vec::new(),
            })
        );
        // `cargo test` names no file; a script path does, and so does
        // `check_paths`.
        assert_eq!(
            repo.second_review_gate().unwrap().check_paths,
            [".github/workflows"]
        );
        repo.check = "scripts/check --all".to_string();
        repo.merge_check = Some("./scripts/merge-check".to_string());
        repo.format = Some("cargo fmt".to_string());
        repo.second_review.as_mut().unwrap().check_paths = vec![".config/nextest.toml".to_string()];
        let gate = repo.second_review_gate().unwrap();
        assert_eq!(
            gate.check_paths,
            [
                ".github/workflows",
                ".config/nextest.toml",
                "scripts/check",
                "scripts/merge-check"
            ]
        );
        // A workflow file is a check change whether or not the config lists it.
        assert_eq!(
            paths_under(&gate.check_paths, &[".github/workflows/ci.yml".to_string()]),
            [".github/workflows/ci.yml"]
        );
        assert_eq!(gate.role, "surveyor");

        for (table, key) in [
            ("paths = [\"a\"]\n", "role"),
            ("paths = [\"a\"]\nrole = \" \"\n", "role"),
            ("paths = [\"\"]\nrole = \"surveyor\"\n", "paths"),
            (
                "role = \"surveyor\"\ncheck_paths = [\"/\"]\n",
                "check_paths",
            ),
            ("role = \"surveyor\"\nreviewers = 2\n", "reviewers"),
        ] {
            let error = Config::parse(&with(table), Path::new(""))
                .unwrap_err()
                .to_string();
            assert!(error.contains(key), "{table}: {error}");
        }
    }

    /// Order O7: `release_hold` loads with its defaults, and each bad form
    /// fails the load naming the key.
    #[test]
    fn release_hold_loads_with_its_defaults_and_a_bad_form_names_its_key() {
        let text = testing::text("yard.db");
        let config = Config::parse(&text, Path::new("")).unwrap();
        assert_eq!(config.repos["example/widgets"].release_hold, None);

        let with =
            |table: &str| format!("{text}\n[repos.\"example/widgets\".release_hold]\n{table}");
        let config = Config::parse(&with("workflow = \"release.yml\"\n"), Path::new("")).unwrap();
        assert_eq!(
            config.repos["example/widgets"].release_hold,
            Some(ReleaseHold {
                workflow: "release.yml".to_string(),
                events: vec!["schedule".to_string(), "workflow_dispatch".to_string()],
                jobs: Vec::new(),
            })
        );
        let config = Config::parse(
            &with("workflow = \"release.yml\"\nevents = [\"schedule\"]\njobs = [\"preflight\"]\n"),
            Path::new(""),
        )
        .unwrap();
        let hold = config.repos["example/widgets"]
            .release_hold
            .clone()
            .unwrap();
        assert_eq!(
            (hold.events, hold.jobs),
            (vec!["schedule".to_string()], vec!["preflight".to_string()])
        );

        for (table, names) in [
            ("events = [\"schedule\"]\n", "workflow"),
            ("workflow = \"\"\n", "workflow"),
            ("workflow = \"release.yml\"\nevents = []\n", "events"),
            ("workflow = \"release.yml\"\nevents = [\"\"]\n", "events"),
            (
                "workflow = \"release.yml\"\njobs = [\"build\", \"\"]\n",
                "jobs",
            ),
        ] {
            let error = Config::parse(&with(table), Path::new(""))
                .unwrap_err()
                .to_string();
            assert!(error.contains(names), "{table}: {error}");
            assert!(error.contains("release_hold"), "{table}: {error}");
        }
        // A key the table does not have is refused by name, with its line.
        let error = Config::parse(
            &with("workflow = \"release.yml\"\nbranch = \"main\"\n"),
            Path::new(""),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("unknown field `branch`"), "{error}");
    }

    #[test]
    fn ci_start_minutes_is_read_defaults_to_fifteen_and_rejects_zero() {
        let text = testing::text("yard.db");
        let config = Config::parse(&text, Path::new("")).unwrap();
        let repo = &config.repos["example/widgets"];
        assert_eq!(repo.ci_start_minutes, 15);
        assert_eq!(repo.ci_start(), Duration::from_secs(15 * 60));

        let line = "ci_start_minutes = 15\n";
        let unset = text.replacen(line, "", 1);
        let config = Config::parse(&unset, Path::new("")).unwrap();
        assert_eq!(
            config.repos["example/widgets"].ci_start(),
            Repo::default_ci_start()
        );

        let set = text.replacen(line, "ci_start_minutes = 30\n", 1);
        let config = Config::parse(&set, Path::new("")).unwrap();
        assert_eq!(
            config.repos["example/widgets"].ci_start(),
            Duration::from_secs(30 * 60)
        );

        let zero = text.replacen(line, "ci_start_minutes = 0\n", 1);
        let error = Config::parse(&zero, Path::new("")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("ci_start_minutes must be at least 1"),
            "{error}"
        );
    }

    #[test]
    fn job_timeout_secs_is_read_defaults_to_four_hours_and_rejects_zero() {
        let text = testing::text("yard.db");
        let line = "job_timeout_secs = 14400\n";
        let set = text.replacen(line, "job_timeout_secs = 60\n", 1);
        let config = Config::parse(&set, Path::new("")).unwrap();
        assert_eq!(config.job_timeout(), Duration::from_secs(60));

        let unset = text.replacen(line, "", 1);
        let config = Config::parse(&unset, Path::new("")).unwrap();
        assert_eq!(
            config.job_timeout(),
            Duration::from_secs(DEFAULT_JOB_TIMEOUT_SECS)
        );

        let zero = text.replacen(line, "job_timeout_secs = 0\n", 1);
        let error = Config::parse(&zero, Path::new("")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("job_timeout_secs must be at least 1"),
            "{error}"
        );
    }

    #[test]
    fn session_keep_days_defaults_to_sixty_and_rejects_zero() {
        let text = testing::text("yard.db");
        let line = "session_keep_days = 60\n";
        let unset = text.replacen(line, "", 1);
        let config = Config::parse(&unset, Path::new("")).unwrap();
        assert_eq!(config.jobs.session_keep_days, 60);
        let set = text.replacen(line, "session_keep_days = 90\n", 1);
        let config = Config::parse(&set, Path::new("")).unwrap();
        assert_eq!(config.jobs.session_keep_days, 90);
        let zero = text.replacen(line, "session_keep_days = 0\n", 1);
        let error = Config::parse(&zero, Path::new("")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("session_keep_days must be at least 1"),
            "{error}"
        );
    }

    #[test]
    fn environment_hints_match_as_case_sensitive_substrings_in_config_order() {
        let hints = "\n[[repos.\"example/widgets\".environment_hints]]\n\
            pattern = \"from_session\"\nhint = \"first\"\n\
            [[repos.\"example/widgets\".environment_hints]]\n\
            pattern = \"disk\"\nhint = \"second\"\n\
            [[repos.\"example/widgets\".environment_hints]]\n\
            pattern = \"session\"\nhint = \"third\"\n";
        let text = testing::text("yard.db") + hints;
        let config = Config::parse(&text, Path::new("")).unwrap();
        let repo = &config.repos["example/widgets"];
        assert_eq!(
            environment_hints(
                &repo.environment_hints,
                "test refuses from_session; disk full"
            ),
            ["first", "second", "third"]
        );
        assert_eq!(
            environment_hints(&repo.environment_hints, "a new session"),
            ["third"]
        );
        assert!(environment_hints(&repo.environment_hints, "FROM_SESSION").is_empty());

        let unset = Config::parse(&testing::text("yard.db"), Path::new("")).unwrap();
        assert!(unset.repos["example/widgets"].environment_hints.is_empty());

        for bad in [
            text.replacen("pattern = \"disk\"", "pattern = \"\"", 1),
            text.replacen("hint = \"second\"", "hint = \"\"", 1),
        ] {
            let error = Config::parse(&bad, Path::new("")).unwrap_err();
            assert!(error.to_string().contains("may not be empty"), "{error}");
        }
    }

    #[test]
    fn repo_docs_load_and_name_files_by_step_label_and_path_each_once() {
        let docs = "\n[repos.\"example/widgets\".docs]\n\
            always = [\"AGENTS.md\", \"docs/workflow.md\"]\n\
            by_step = { build = [\"docs/code-quality.md\", \"AGENTS.md\"], review-behaviour = [\"docs/ux.md\"] }\n\
            by_label = { \"area:tui\" = [\"docs/tui.md\"], \"area:cli\" = [\"docs/cli.md\"] }\n\
            by_path = { \"Cargo.toml\" = [\"docs/dependencies.md\"], \"crates/*/tests/\" = [\"docs/testing.md\"] }\n\
            rule = \"When code and a doc disagree, the doc wins.\"\n";
        let text = testing::text("yard.db") + docs;
        let config = Config::parse(&text, Path::new("")).unwrap();
        let docs = &config.repos["example/widgets"].docs;
        assert_eq!(
            docs.rule.as_deref(),
            Some("When code and a doc disagree, the doc wins.")
        );
        let labels = ["area:tui".to_string(), "bug".to_string()];
        let changed = ["crates/app/tests/screens.rs".to_string()];
        // A build reads no diff: the path lists are not named to it.
        assert_eq!(
            docs.named(JobKind::Build, &labels, &changed),
            [
                "AGENTS.md",
                "docs/workflow.md",
                "docs/code-quality.md",
                "docs/tui.md"
            ]
        );
        assert_eq!(
            docs.named(JobKind::Fix, &labels, &changed),
            [
                "AGENTS.md",
                "docs/workflow.md",
                "docs/tui.md",
                "docs/testing.md"
            ]
        );
        assert_eq!(
            docs.named(JobKind::Behaviour, &[], &["Cargo.toml".to_string()]),
            [
                "AGENTS.md",
                "docs/workflow.md",
                "docs/ux.md",
                "docs/dependencies.md"
            ]
        );

        let unset = Config::parse(&testing::text("yard.db"), Path::new("")).unwrap();
        let unset = &unset.repos["example/widgets"].docs;
        assert_eq!(unset, &Docs::default());
        assert!(unset.named(JobKind::Fix, &labels, &changed).is_empty());

        let bad = text.replacen("review-behaviour = [", "deploy = [", 1);
        assert!(Config::parse(&bad, Path::new("")).is_err());
    }

    #[test]
    fn a_docs_path_key_is_a_prefix_in_which_a_star_is_one_directory() {
        assert!(under("Cargo.toml", "Cargo.toml"));
        assert!(!under("Cargo.toml", "crates/app/Cargo.toml"));
        assert!(under(".github/workflows/", ".github/workflows/ci.yml"));
        assert!(!under(".github/workflows/", ".github/dependabot.yml"));
        assert!(under("crates/*/tests/", "crates/app/tests/screens.rs"));
        assert!(!under("crates/*/tests/", "crates/app/src/tests/x.rs"));
        assert!(!under("crates/*/tests/", "crates/tests/x.rs"));
        assert!(under("crates/*", "crates/app/src/lib.rs"));
        assert!(!under("crates/*", "crates/"));
        assert!(!under("crates/*", "crates/README.md"));
    }

    #[test]
    fn the_merge_measure_is_read_per_repo_with_its_defaults() {
        let text = testing::text("yard.db");
        let config = Config::parse(&text, Path::new("")).unwrap();
        let measure = config.repos["example/widgets"].merge_measure();
        assert_eq!(measure.limit, 30);
        assert_eq!(measure.uncounted, [Glob::parse("Cargo.lock").unwrap()]);
        assert!(measure.always_full.is_empty());

        let unset = text
            .replacen("merge_full_review_lines = 30\n", "", 1)
            .replacen("merge_uncounted = [\"Cargo.lock\"]\n", "", 1);
        let config = Config::parse(&unset, Path::new("")).unwrap();
        assert_eq!(
            config.repos["example/widgets"].merge_measure(),
            MergeMeasure::default()
        );

        let set = text
            .replacen(
                "merge_full_review_lines = 30",
                "merge_full_review_lines = 12",
                1,
            )
            .replacen(
                "# merge_always_full = [\"docs/contracts.md\"]",
                "merge_always_full = [\"docs/**/*.md\"]",
                1,
            );
        let config = Config::parse(&set, Path::new("")).unwrap();
        let measure = config.repos["example/widgets"].merge_measure();
        assert_eq!(measure.limit, 12);
        assert!(measure.always_full[0].matches("docs/design/x.md"));

        let zero = text.replacen(
            "merge_full_review_lines = 30",
            "merge_full_review_lines = 0",
            1,
        );
        let error = Config::parse(&zero, Path::new("")).unwrap_err();
        assert!(error.to_string().contains("at least 1"), "{error}");
        for bad in [
            text.replacen("[\"Cargo.lock\"]", "[\"src/[ab\"]", 1),
            text.replacen(
                "# merge_always_full = [\"docs/contracts.md\"]",
                "merge_always_full = [\"docs/[]\"]",
                1,
            ),
        ] {
            let error = Config::parse(&bad, Path::new("")).unwrap_err();
            assert!(error.to_string().contains("glob"), "{error}");
        }
    }

    #[test]
    fn a_repos_check_settings_fall_back_to_the_global_ones() {
        let text = testing::text("yard.db");
        let with = |keys: &str| {
            text.replacen(
                "check = \"cargo test\"\n",
                &format!("check = \"cargo test\"\n{keys}\n"),
                1,
            )
        };
        let config = Config::parse(&text, Path::new("")).unwrap();
        let repo = &config.repos["example/widgets"];
        assert_eq!(config.repo_check_timeout(repo), config.check_timeout());
        assert_eq!(config.repo_base_timeout(repo), config.check_timeout());
        assert_eq!(config.repo_check_env(repo), config.jobs.check_env);

        let config = Config::parse(&with("check_timeout_secs = 5400"), Path::new("")).unwrap();
        let repo = &config.repos["example/widgets"];
        assert_eq!(config.repo_check_timeout(repo), Duration::from_secs(5400));
        assert_eq!(config.repo_base_timeout(repo), Duration::from_secs(5400));

        let both = with("check_timeout_secs = 5400\nbase_timeout_secs = 600");
        let config = Config::parse(&both, Path::new("")).unwrap();
        let repo = &config.repos["example/widgets"];
        assert_eq!(config.repo_base_timeout(repo), Duration::from_secs(600));

        // `merge_check` is unset unless a repo names one.
        let config = Config::parse(&text, Path::new("")).unwrap();
        assert_eq!(config.repos["example/widgets"].merge_check, None);
        let set = with("merge_check = \"sh yard/scripts/merge-check.sh\"");
        let config = Config::parse(&set, Path::new("")).unwrap();
        assert_eq!(
            config.repos["example/widgets"].merge_check.as_deref(),
            Some("sh yard/scripts/merge-check.sh")
        );

        // `migrations` is unset unless a repo names its directory and format.
        let config = Config::parse(&text, Path::new("")).unwrap();
        assert_eq!(config.repos["example/widgets"].migrations, None);
        let set = with(
            "migrations = { dir = \"yard/src/store/migrations\", version = \"YYYYMMDDHHMM\" }",
        );
        let config = Config::parse(&set, Path::new("")).unwrap();
        assert_eq!(
            config.repos["example/widgets"].migrations,
            Some(crate::ports::git::Migrations {
                dir: "yard/src/store/migrations".to_string(),
                version: crate::ports::git::VersionFormat::Minute,
            })
        );
        let bad = with("migrations = { dir = \"m\", version = \"YYYY\" }");
        assert!(Config::parse(&bad, Path::new("")).is_err());

        // `format` is unset unless a repo names one (t-540).
        let config = Config::parse(&text, Path::new("")).unwrap();
        assert_eq!(config.repos["example/widgets"].format, None);
        let set = with("format = \"cargo fmt --manifest-path yard/Cargo.toml\"");
        let config = Config::parse(&set, Path::new("")).unwrap();
        assert_eq!(
            config.repos["example/widgets"].format.as_deref(),
            Some("cargo fmt --manifest-path yard/Cargo.toml")
        );

        for bad in [
            "failed_test_pattern = '('",
            "failed_test_pattern = 'FAIL .*'",
            "failed_test_pattern = ['^FAIL (.+)$', 'FAIL .*']",
            "failed_test_pattern = []",
        ] {
            let error = Config::parse(&with(bad), Path::new("")).unwrap_err();
            assert!(error.to_string().contains("failed_test_pattern"), "{error}");
        }
        let list = with("failed_test_pattern = ['^test (\\S+) \\.\\.\\. FAILED$', '^FAIL (.+)$']");
        let config = Config::parse(&list, Path::new("")).unwrap();
        let patterns = config.repos["example/widgets"].failed_test_pattern.clone();
        assert_eq!(patterns.map(|p| p.list().len()), Some(2));
        for bad in [
            "running_test_pattern = '('",
            "running_test_pattern = 'running .*'",
        ] {
            let error = Config::parse(&with(bad), Path::new("")).unwrap_err();
            assert!(
                error.to_string().contains("running_test_pattern"),
                "{error}"
            );
        }
        // `test_report` is unset unless named, and must stay in the worktree.
        assert_eq!(config.repos["example/widgets"].test_report, None);
        let set = with("test_report = 'target/nextest/default/junit.xml'");
        let config = Config::parse(&set, Path::new("")).unwrap();
        assert_eq!(
            config.repos["example/widgets"].test_report.as_deref(),
            Some("target/nextest/default/junit.xml")
        );
        for bad in [
            "test_report = ''",
            "test_report = '/tmp/junit.xml'",
            "test_report = '../junit.xml'",
        ] {
            let error = Config::parse(&with(bad), Path::new("")).unwrap_err();
            assert!(error.to_string().contains("test_report"), "{error}");
        }
    }

    #[test]
    fn a_deep_path_prefix_matches_whole_components_only() {
        let repo = Repo {
            merge_check: None,
            migrations: None,
            base_branch: "main".to_string(),
            check: "true".to_string(),
            check_tests: None,
            format: None,
            check_timeout_secs: None,
            base_timeout_secs: None,
            check_env: None,
            failed_test_pattern: None,
            running_test_pattern: None,
            test_report: None,
            deep_paths: vec!["yard/src/store/".to_string(), "yard/src/ports".to_string()],
            ci_start_minutes: 15,
            required_checks: Vec::new(),
            main_checks: Vec::new(),
            environment_hints: Vec::new(),
            docs: Default::default(),
            merge_full_review_lines: DEFAULT_MERGE_FULL_REVIEW_LINES,
            merge_uncounted: Vec::new(),
            merge_always_full: Vec::new(),
            labels: Vec::new(),
            ci_labels: Vec::new(),
            only_label: None,
            team_logins: Vec::new(),
            sighting_logins: Vec::new(),
            quiet_close: None,
            milestones: Vec::new(),
            import: Import::default(),
            export: Export::default(),
            release_hold: None,
            red_main_holds_merges: true,
            pull_requests: PullRequests::default(),
            second_review: None,
            lanes: None,
            builds: None,
            build_mem_gb: 0,
            build_free_gb: 0,
            receipt_days: 3,
            pipeline: None,
            ticket_template: None,
            pr_template: None,
            briefs: None,
            job_build_dir: JobBuildDir::Slot,
            cache_max_gb: None,
        };
        let touches = |paths: &[&str]| {
            let paths: Vec<String> = paths.iter().map(|path| path.to_string()).collect();
            touches_deep(&repo.deep_paths, &paths)
        };
        assert!(touches(&["yard/src/store/mod.rs"]));
        assert!(touches(&["yard/src/ports/github/live.rs"]));
        assert!(touches(&["README.md", "yard/src/ports"]));
        assert!(!touches(&["yard/src/storefront.rs"]));
        assert!(!touches(&["yard/src/cli.rs", "yard/tests/service.rs"]));
        assert!(!touches(&[]));
    }

    /// The `[models]` section with `body` in place of the example's.
    fn with_models(body: &str) -> String {
        let text = testing::text("yard.db");
        let start = text.find("[models]").unwrap();
        let end = text.find("# The role sent the note").unwrap();
        serve_all(&format!("{}{body}\n{}", &text[..start], &text[end..]))
    }

    /// `text` with the example's claude harness serving every model these
    /// tests name.
    fn serve_all(text: &str) -> String {
        let models = "models = [\"claude-\", \"model-a\", \"model-b\"]";
        assert!(text.contains(models));
        text.replacen(
            models,
            "models = [\"claude-\", \"model-\", \"a\", \"b\", \"c\", \"d\", \"m1\", \"m2\", \"n\", \"q\", \"s\", \"role-\"]",
            1,
        )
    }

    const REVIEWS: &str = "review = { model = \"model-b\", family = \"family-b\" }\n\
        behaviour = { model = \"model-b\", family = \"family-b\" }\n\
        verify = { model = \"model-b\", family = \"family-b\" }\n";

    /// The key the step test's second questions entry ends on.
    const WEEKLY: &str = "quota_key = \"weekly\"";

    #[test]
    fn a_step_loads_as_one_table_a_list_or_a_table_of_the_three_tiers() {
        let body = format!(
            "[models]\n{REVIEWS}\
             diagnose = {{ model = \"model-a\", family = \"family-a\" }}\n\
             questions = [{{ model = \"q1\", family = \"family-a\" }}, \
                          {{ model = \"q2\", family = \"family-c\", provider = \"p2\", \
                            quota_key = \"weekly\" }}]\n\
             fix = {{ model = \"model-a\", family = \"family-a\" }}\n\
             [models.build]\n\
             small = {{ model = \"s\", family = \"family-a\" }}\n\
             normal = [{{ model = \"n1\", family = \"family-a\" }}, {{ model = \"n2\", family = \"family-a\" }}]\n\
             deep = [{{ model = \"d\", family = \"family-a\" }}]\n"
        );
        let config = Config::parse(&with_models(&body), Path::new("")).unwrap();
        let models = &config.models;
        let names = |list: &[Model]| list.iter().map(|m| m.model.clone()).collect::<Vec<_>>();
        // One table is a list of one at every tier.
        for tier in Tier::ALL {
            assert_eq!(names(models.diagnose.get(tier)), ["model-a"]);
            assert_eq!(names(models.questions.get(tier)), ["q1", "q2"]);
        }
        assert_eq!(names(models.build.get(Tier::Small)), ["s"]);
        assert_eq!(names(models.build.get(Tier::Normal)), ["n1", "n2"]);
        assert_eq!(names(models.build.get(Tier::Deep)), ["d"]);
        let first = &models.questions.get(Tier::Normal)[0];
        assert_eq!(
            (first.provider(), first.quota_key.as_deref()),
            ("model:q1".to_string(), None)
        );
        let second = &models.questions.get(Tier::Normal)[1];
        assert_eq!(
            (second.provider(), second.quota_key.as_deref()),
            ("p2".to_string(), Some("weekly"))
        );

        assert_eq!(first.harness, None);

        // `harness` is a name, [a-z][a-z0-9-]*.
        let named = body.replacen(WEEKLY, &format!("{WEEKLY}, harness = \"code-2\""), 1);
        let config = Config::parse(&with_models(&named), Path::new("")).unwrap();
        assert_eq!(
            config.models.questions.get(Tier::Normal)[1]
                .harness
                .as_deref(),
            Some("code-2")
        );
        for bad in ["", "2code", "Code", "code_2", "-code"] {
            let bad = body.replacen(WEEKLY, &format!("{WEEKLY}, harness = {bad:?}"), 1);
            let error = Config::parse(&with_models(&bad), Path::new("")).unwrap_err();
            assert!(error.to_string().contains("[a-z][a-z0-9-]*"), "{error}");
        }

        // An old config's `weight`, which the price list's cost replaced,
        // fails naming the key.
        let weighted = body.replacen(WEEKLY, &format!("{WEEKLY}, weight = 3"), 1);
        let error = Config::parse(&with_models(&weighted), Path::new("")).unwrap_err();
        assert!(
            error.to_string().contains("unknown field `weight`"),
            "{error}"
        );

        // A table missing a tier, an empty list: each fails.
        for bad in [
            body.replacen("deep = [{ model = \"d\", family = \"family-a\" }]\n", "", 1),
            body.replacen(
                "deep = [{ model = \"d\", family = \"family-a\" }]",
                "deep = []",
                1,
            ),
            body.replacen("deep = [", "other = [", 1),
        ] {
            assert!(
                Config::parse(&with_models(&bad), Path::new("")).is_err(),
                "{bad}"
            );
        }
        let error = Config::parse(
            &with_models(&body.replacen(
                "deep = [{ model = \"d\", family = \"family-a\" }]\n",
                "",
                1,
            )),
            Path::new(""),
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("missing field `deep`"),
            "{error}"
        );
    }

    #[test]
    fn a_review_list_with_no_family_outside_the_author_lists_fails() {
        let text = testing::text("yard.db");
        // Every review entry of the build's family.
        let same = text.replacen(
            "[models.review.deep]\nmodel = \"model-b\"\neffort = \"high\"\nfamily = \"family-b\"",
            "[models.review.deep]\nmodel = \"model-b\"\neffort = \"high\"\nfamily = \"family-a\"",
            1,
        );
        let error = Config::parse(&same, Path::new("")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("review at tier deep has no entry of a family outside"),
            "{error}"
        );
        // A family only a fix list at another tier names counts as an author.
        let body = "[models]\ndiagnose = { model = \"a\", family = \"family-a\" }\n\
             questions = { model = \"a\", family = \"family-a\" }\n\
             build = { model = \"a\", family = \"family-a\" }\n\
             review = [{ model = \"c\", family = \"family-c\" }]\n\
             behaviour = [{ model = \"a\", family = \"family-a\" }, { model = \"b\", family = \"family-b\" }]\n\
             verify = { model = \"b\", family = \"family-b\" }\n\
             [models.fix]\nsmall = { model = \"a\", family = \"family-a\" }\n\
             normal = { model = \"a\", family = \"family-a\" }\n\
             deep = { model = \"c\", family = \"family-c\" }\n";
        let error = Config::parse(&with_models(body), Path::new("")).unwrap_err();
        assert!(
            error.to_string().contains("[models] review at tier small"),
            "{error}"
        );
        // A list with one entry outside them loads.
        let fine = body.replacen(
            "[{ model = \"c\", family = \"family-c\" }]",
            "[{ model = \"c\", family = \"family-c\" }, { model = \"b\", family = \"family-b\" }]",
            1,
        );
        assert!(Config::parse(&with_models(&fine), Path::new("")).is_ok());
    }

    #[test]
    fn a_roles_activation_keys_load_and_a_bad_wake_on_is_refused() {
        let full = testing::text("yard.db");
        let table = "\n[roles.flywheel]\nwake_on = [\"ticket:*:new\", \"ticket:*:parked:ci_failed\", \
                     \"post:alert\"]\nmax_parallel = 3\nactivation_max_minutes = 20\n\
                     attach_stale_secs = 60\n";
        let config = Config::parse(&(full.clone() + table), Path::new("")).unwrap();
        let role = config.role("flywheel");
        assert_eq!(role.wake_on.len(), 3);
        assert_eq!(
            (
                role.max_parallel,
                role.activation_max_minutes,
                role.attach_stale_secs
            ),
            (3, 20, 60)
        );
        // No charter or model: the table loads, and starts no activation.
        assert!(config.activating_roles().is_empty());
        assert_eq!(config.park_routing().attach_stale_secs["flywheel"], 60);
        for bad in ["at:2026-12-01T00:00Z", "topic:4:closed", "ticket:*:opened"] {
            let text = format!("{full}\n[roles.flywheel]\nwake_on = [{bad:?}]\n");
            let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
            assert!(error.contains("wake_on") && error.contains(bad), "{error}");
        }
        let error = Config::parse(
            &format!("{full}\n[roles.flywheel]\nmax_parallel = 0\n"),
            Path::new(""),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("max_parallel"), "{error}");
    }

    #[test]
    fn an_unknown_key_is_an_error_at_any_depth() {
        let full = testing::text("yard.db");
        for (find, replace) in [
            ("database =", "databse = \"x\"\ndatabase ="),
            ("lanes = 2", "lanes = 2\nlane = 3"),
            ("app_id = 1", "app_id = 1\nsecret = \"x\""),
            ("check_tmp =", "check_temp = \"x\"\ncheck_tmp ="),
            ("[models]", "[models]\ncheck = { model = \"m\" }"),
            ("effort = \"high\"", "effrot = \"high\""),
        ] {
            let text = full.replacen(find, replace, 1);
            let error = Config::parse(&text, Path::new("")).unwrap_err();
            assert!(error.to_string().contains("unknown field"), "{error}");
        }
    }

    /// The shipped example serves every model it lists, each by one
    /// harness.
    #[test]
    fn the_example_serves_every_model_it_lists() {
        let config = Config::parse(&testing::text("yard.db"), Path::new("")).unwrap();
        let mut seen = 0;
        for (_, step) in config.models.steps() {
            for entry in Tier::ALL.iter().flat_map(|tier| step.get(*tier)) {
                assert!(
                    config.harness_for(&entry.model).is_some(),
                    "{}",
                    entry.model
                );
                seen += 1;
            }
        }
        assert!(seen > 0);
        let (name, claude) = config.harness_for("claude-opus-5-5").unwrap();
        assert_eq!(name, "claude");
        assert_eq!(claude.program, "claude");
        assert!(claude.carries_env);
        // Its sessions run in a daemon that does not get the job's
        // environment.
        let (name, fiber) = config.harness_for("fiber/provider/model").unwrap();
        assert_eq!(name, "fiber");
        assert!(!fiber.carries_env);
        let (name, muse) = config.harness_for("muse/muse-spark-1.3").unwrap();
        assert_eq!(name, "muse");
        assert_eq!(muse.program, "muse");
    }

    /// A Muse model loads with `[harness.muse]` and fails without it.
    #[test]
    fn a_muse_model_needs_the_muse_harness() {
        let text = testing::text("yard.db").replacen(
            "model = \"model-b\"",
            "model = \"muse/muse-spark-1.3\"",
            1,
        );
        assert!(Config::parse(&text, Path::new("")).is_ok());
        let without = text.replacen(
            "[harness.muse]\nprogram = \"muse\"\nmodels = [\"muse/\"]\n",
            "",
            1,
        );
        assert_ne!(without, text);
        let error = Config::parse(&without, Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("model \"muse/muse-spark-1.3\" is served by no harness"),
            "{error}"
        );
    }

    #[test]
    fn a_model_no_harness_serves_fails_to_load() {
        let text = testing::text("yard.db").replacen(
            "models = [\"claude-\", \"model-a\", \"model-b\"]",
            "models = [\"claude-\", \"model-a\"]",
            1,
        );
        let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
        assert!(
            error.contains("model \"model-b\" is served by no harness"),
            "{error}"
        );
    }

    #[test]
    fn a_model_two_harnesses_serve_fails_naming_both() {
        let text = testing::text("yard.db").replacen(
            "models = [\"fiber/\"]",
            "models = [\"fiber/\", \"model-\"]",
            1,
        );
        let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
        assert!(error.contains("model \"model-a\""), "{error}");
        assert!(error.contains("[harness.claude]"), "{error}");
        assert!(error.contains("[harness.fiber]"), "{error}");
    }

    /// The `summarise` list is checked like every other: a model no harness
    /// serves, or two serve, fails the load.
    #[test]
    fn a_summarise_model_no_harness_serves_or_two_serve_fails_to_load() {
        let with = |model: &str| {
            testing::text("yard.db")
                + &format!(
                    "\n[models.summarise]\nsmall = [{{ model = \"{model}\", family = \"family-a\" }}]\n\
                     normal = [{{ model = \"{model}\", family = \"family-a\" }}]\n\
                     deep = [{{ model = \"{model}\", family = \"family-a\" }}]\n"
                )
        };
        let error = Config::parse(&with("nobody-serves-this"), Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(
                "[models] summarise: model \"nobody-serves-this\" is served by no harness"
            ),
            "{error}"
        );
        let both = with("model-a").replacen(
            "models = [\"fiber/\"]",
            "models = [\"fiber/\", \"model-\"]",
            1,
        );
        let error = Config::parse(&both, Path::new("")).unwrap_err().to_string();
        assert!(error.contains("model \"model-a\""), "{error}");
        assert!(error.contains("[harness.fiber]"), "{error}");
        Config::parse(&with("model-a"), Path::new("")).unwrap();
    }

    /// A harness is one yard drives: any other name fails the load, and
    /// a `via` key is no longer read.
    #[test]
    fn a_harness_yard_has_no_driver_for_fails_to_load() {
        let full = testing::text("yard.db");
        let other = full
            + "\n[harness.example-agent]\nprogram = \"example-agent\"\nmodels = [\"other-\"]\n";
        let error = Config::parse(&other, Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("[harness.example-agent]: yard has no driver for harness"),
            "{error}"
        );
        assert!(error.contains("claude, fiber"), "{error}");
        let via = testing::text("yard.db").replacen(
            "program = \"claude\"",
            "program = \"claude\"\nvia = \"builtin\"",
            1,
        );
        let error = Config::parse(&via, Path::new("")).unwrap_err().to_string();
        assert!(error.contains("unknown field `via`"), "{error}");
        let delegate =
            testing::text("yard.db").replacen("[jobs]", "[jobs]\ndelegate = \"delegate\"", 1);
        let error = Config::parse(&delegate, Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown field `delegate`"), "{error}");
    }

    /// `[jobs] path` is required, and nothing falls back to `yardd`'s own
    /// `PATH`: a file without it, or with it empty, does not load, and the
    /// refusal names the key, the file and this process's `PATH` as a line
    /// to copy in (D-268-1).
    #[test]
    fn a_config_without_jobs_path_is_refused_naming_the_key_the_file_and_this_path() {
        let full = testing::text("yard.db");
        let line = full
            .lines()
            .find(|line| line.starts_with("path = "))
            .unwrap()
            .to_string();
        // hermetic: the refusal names this process's own PATH, and the test compares it.
        let here = std::env::var("PATH").unwrap();
        let copy = path_line(&here);
        for text in [
            full.replacen(&line, "", 1),
            full.replacen(&line, "path = \"\"", 1),
        ] {
            let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
            assert!(error.contains("[jobs] path is not set"), "{error}");
            assert!(error.contains(&copy), "{error}");
            let dir = crate::testing::temp_path("no-path");
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join("yard.toml");
            std::fs::write(&file, &text).unwrap();
            let error = Config::load(&file).unwrap_err().to_string();
            let _ = std::fs::remove_dir_all(&dir);
            assert!(error.contains(&file.display().to_string()), "{error}");
            assert!(error.contains("[jobs] path is not set"), "{error}");
        }
        let config = Config::parse(&full, Path::new("")).unwrap();
        assert_eq!(
            config.jobs.path,
            "/var/lib/yard/.cargo/bin:/usr/local/bin:/usr/bin:/bin"
        );
    }

    #[test]
    fn an_idle_window_of_zero_fails() {
        for key in ["idle_secs", "tool_idle_secs"] {
            let text =
                testing::text("yard.db").replacen("[jobs]", &format!("[jobs]\n{key} = 0"), 1);
            let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
            assert!(error.contains(&format!("[jobs] {key} is 0")), "{error}");
        }
    }

    #[test]
    fn an_activating_role_with_no_daily_budget_is_warned_about_and_a_long_session_is_not() {
        let full = testing::text("yard.db");
        // No `[roles]` table: surveyor, flywheel and switchyard are long
        // sessions, so nothing is warned about.
        let config = Config::parse(&full, Path::new("")).unwrap();
        assert!(config.warnings().is_empty());
        assert!(config.park_routing().unbudgeted.is_empty());
        let tables = "\n[roles.reviewer]\n\n[roles.builder]\nmax_tokens_per_day = 500000\n\
                      \n[roles.session]\nactivations = false\n";
        let config = Config::parse(&(full + tables), Path::new("")).unwrap();
        assert!(config.role("reviewer").activations);
        assert_eq!(config.role("builder").max_tokens_per_day, Some(500_000));
        assert_eq!(config.park_routing().unbudgeted, ["reviewer"]);
        let mut activating = config.park_routing().starting;
        activating.sort();
        assert_eq!(activating, ["builder", "reviewer"]);
        let warnings = config.warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("reviewer") && warnings[0].contains("max_tokens_per_day"));
        assert!(
            warnings[0].contains("post to it starts nothing"),
            "{}",
            warnings[0]
        );
    }

    #[test]
    fn a_role_table_sets_its_caps_and_budgets_and_refuses_unknown_keys() {
        let full = testing::text("yard.db");
        let config = Config::parse(&full, Path::new("")).unwrap();
        assert_eq!(config.role("flywheel"), Role::default());
        assert_eq!(Role::default().lessons_always_max_bytes, 8000);
        assert_eq!(Role::default().lessons_matched_max_bytes, 8000);
        let table = "\n[roles.flywheel]\ncommitments_cap = 5\n\
                     lessons_always_max_bytes = 600\nlessons_matched_max_bytes = 700\n";
        let config = Config::parse(&(full.clone() + table), Path::new("")).unwrap();
        let role = config.role("flywheel");
        assert_eq!(
            (
                role.commitments_cap,
                role.lessons_always_max_bytes,
                role.lessons_matched_max_bytes
            ),
            (5, 600, 700)
        );
        assert_eq!(config.role("surveyor"), Role::default());
        let unknown = full + "\n[roles.flywheel]\nlessons_max_bytes = 1\n";
        let error = Config::parse(&unknown, Path::new("")).unwrap_err();
        assert!(error.to_string().contains("unknown field"), "{error}");
    }

    #[test]
    fn a_compaction_window_under_what_claude_code_accepts_fails_config_load() {
        let full = testing::text("yard.db");
        let role = Role::default();
        assert_eq!(
            (
                role.compact_window_tokens,
                role.compaction_hooks,
                role.restore_posts_max_bytes
            ),
            (150_000, true, 12_000)
        );
        let table = |more: &str| format!("{full}\n[roles.flywheel]\n{more}");
        let config = Config::parse(
            &table("compact_window_tokens = 100000\ncompaction_hooks = false\n"),
            Path::new(""),
        )
        .unwrap();
        let role = config.role("flywheel");
        assert_eq!(
            (role.compact_window_tokens, role.compaction_hooks),
            (100_000, false)
        );
        let error =
            Config::parse(&table("compact_window_tokens = 99999\n"), Path::new("")).unwrap_err();
        assert!(
            error.to_string().contains("compact_window_tokens is 99999"),
            "{error}"
        );
    }

    #[test]
    fn a_charter_over_its_cap_or_budgets_past_the_brief_cap_fail_config_load() {
        let full = testing::text("yard.db");
        let dir = crate::testing::TempDir::new("charter", "cap");
        std::fs::write(dir.path().join("charter.md"), "x".repeat(101)).unwrap();
        let table =
            |more: &str| format!("{full}\n[roles.coordinator]\ncharter = \"charter.md\"\n{more}");
        let config = Config::parse(&table("charter_max_bytes = 115\n"), dir.path()).unwrap();
        let role = config.role("coordinator");
        assert_eq!(role.charter, Some(dir.path().join("charter.md")));
        assert_eq!(
            (role.decisions_max_bytes, role.brief_max_bytes),
            (6000, 98304)
        );
        // The cap holds the rendered part: the file and its 14-byte heading.
        let error = Config::parse(&table("charter_max_bytes = 114\n"), dir.path()).unwrap_err();
        assert!(
            error.to_string().contains("101 bytes")
                && error
                    .to_string()
                    .contains("more than charter_max_bytes 114"),
            "{error}"
        );
        for key in [
            "subject_max_bytes",
            "commitments_max_bytes",
            "decisions_max_bytes",
            "factory_max_bytes",
            "headlines_max_bytes",
            "journal_max_bytes",
            "journal_session_max_bytes",
            "lessons_matched_max_bytes",
            "lessons_always_max_bytes",
        ] {
            for small in [0, 1, 511] {
                let error = Config::parse(&table(&format!("{key} = {small}\n")), dir.path());
                let error = error.unwrap_err().to_string();
                assert!(error.contains(&format!("{key} is {small}")), "{error}");
            }
        }
        let error = Config::parse(&table("subject_max_bytes = 35900\n"), dir.path()).unwrap_err();
        let error = error.to_string();
        assert!(error.contains("subject_max_bytes 35900"), "{error}");
        assert!(error.contains("headlines_max_bytes 3000"), "{error}");
        assert!(error.contains("decisions_max_bytes 6000"), "{error}");
        assert!(error.contains("journal_max_bytes 4000"), "{error}");
        assert!(
            error.contains("sum to 98500, more than brief_max_bytes 98304"),
            "{error}"
        );
        let raised = table("subject_max_bytes = 35900\nbrief_max_bytes = 98500\n");
        assert!(Config::parse(&raised, dir.path()).is_ok());
        // The improve brief's input budgets, the charter's among them,
        // hold to improve_brief_max_bytes (roles.md section 4).
        let low = table("improve_brief_max_bytes = 137999\n");
        let error = Config::parse(&low, dir.path()).unwrap_err().to_string();
        assert!(error.contains("owner 16000"), "{error}");
        assert!(error.contains("charter 12000"), "{error}");
        assert!(
            error.contains("sum to 138000, more than improve_brief_max_bytes 137999"),
            "{error}"
        );
        let exact = table("improve_brief_max_bytes = 138000\nimprove_every_hours = 0\n");
        let parsed = Config::parse(&exact, dir.path()).unwrap();
        assert_eq!(parsed.role("coordinator").improve_every_hours, 0);
        // Two budgets at the largest integer a config holds refuse, naming
        // the budgets and the sum, rather than overflow the sum.
        let huge = i64::MAX;
        let wrapped = format!("subject_max_bytes = {huge}\ndecisions_max_bytes = {huge}\n");
        let error = Config::parse(&table(&wrapped), dir.path()).unwrap_err();
        let error = error.to_string();
        assert!(
            error.contains(&format!("subject_max_bytes {huge}")),
            "{error}"
        );
        assert!(
            error.contains(&format!("decisions_max_bytes {huge}")),
            "{error}"
        );
        assert!(error.contains("more than brief_max_bytes"), "{error}");
    }

    #[test]
    fn a_role_s_model_takes_one_table_a_list_or_a_table_of_tiers() {
        let full = serve_all(&testing::text("yard.db"));
        let names = |config: &Config| {
            let step = config.role("flywheel").model.unwrap();
            Tier::ALL.map(|tier| {
                step.get(tier)
                    .iter()
                    .map(|m| m.model.clone())
                    .collect::<Vec<_>>()
            })
        };
        let one = full.clone()
            + "\n[roles.flywheel]\nmodel = { model = \"role-model\", family = \"family-a\" }\n";
        let config = Config::parse(&one, Path::new("")).unwrap();
        assert_eq!(names(&config), [["role-model"]; 3]);
        let list = full.clone()
            + "\n[roles.flywheel]\nmodel = [{ model = \"m1\", family = \"family-a\" }, \
               { model = \"m2\", family = \"family-b\" }]\n";
        let config = Config::parse(&list, Path::new("")).unwrap();
        assert_eq!(names(&config), [["m1", "m2"]; 3]);
        let tiers = full.clone()
            + "\n[roles.flywheel.model]\nsmall = { model = \"s\", family = \"family-a\" }\n\
               normal = { model = \"n\", family = \"family-a\" }\n\
               deep = [{ model = \"d\", family = \"family-a\" }]\n";
        let config = Config::parse(&tiers, Path::new("")).unwrap();
        assert_eq!(names(&config), [["s"], ["n"], ["d"]]);
        // A tier table missing a tier fails, as it does under `[models]`.
        let missing = tiers.replacen("deep = ", "other = ", 1);
        assert!(Config::parse(&missing, Path::new("")).is_err());
        // A role `effort` key fails, naming the model step to put it on.
        let effort = one.clone() + "effort = \"high\"\n";
        let error = Config::parse(&effort, Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("[roles.flywheel] effort") && error.contains("model step"),
            "{error}"
        );
        // No `model`: none.
        let none = full + "\n[roles.flywheel]\ncommitments_cap = 5\n";
        assert!(
            Config::parse(&none, Path::new(""))
                .unwrap()
                .role("flywheel")
                .model
                .is_none()
        );
    }

    #[test]
    fn workflows_is_the_one_grant_switchyards_by_default() {
        use Grant::*;
        let full = testing::text("yard.db");
        let config = Config::parse(&full, Path::new("")).unwrap();
        let grants = |config: &Config, name| -> Option<Vec<Grant>> {
            config
                .grants(name)
                .map(|grants| grants.into_iter().collect())
        };
        assert_eq!(grants(&config, "surveyor"), Some(vec![]));
        assert_eq!(grants(&config, "flywheel"), Some(vec![]));
        assert_eq!(grants(&config, "switchyard"), Some(vec![Workflows]));
        assert_eq!(grants(&config, "coordinator"), None);
        let tables = "\n[roles.coordinator]\nmay = [\"workflows\"]\n\n\
                      [roles.switchyard]\nmay_not = [\"workflows\"]\n";
        let config = Config::parse(&(full.clone() + tables), Path::new("")).unwrap();
        assert_eq!(grants(&config, "coordinator"), Some(vec![Workflows]));
        assert_eq!(grants(&config, "switchyard"), Some(vec![]));
    }

    #[test]
    fn a_removed_or_unknown_grant_fails_the_load_naming_ticket_17() {
        let full = testing::text("yard.db");
        for name in [
            "close",
            "tier",
            "block",
            "run",
            "pause",
            "settle",
            "models",
            "cancel",
            "caps",
            "caps_lower",
            "cache",
        ] {
            for key in ["may", "may_not"] {
                let text = format!("{full}\n[roles.coordinator]\n{key} = [\"{name}\"]\n");
                let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
                assert!(
                    error.contains(&format!("grant `{name}` is gone"))
                        && error.contains("identities.md ticket 17"),
                    "{key} {name}: {error}"
                );
            }
        }
        for line in [
            "may = [\"merge\"]",
            "may_not = [\"rule\"]",
            "may = [\"Workflows\"]",
        ] {
            let text = format!("{full}\n[roles.coordinator]\n{line}\n");
            let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
            assert!(
                error.contains("unknown grant") && error.contains("ticket 17"),
                "{line}: {error}"
            );
        }
    }

    #[test]
    fn the_built_ins_are_roles_whether_or_not_the_table_names_them() {
        let full = testing::text("yard.db");
        let names = |more: &str| {
            let config = Config::parse(&(full.clone() + more), Path::new("")).unwrap();
            config.role_names().join(" ")
        };
        assert_eq!(names(""), "surveyor flywheel switchyard");
        assert_eq!(names("\n[roles]\n"), "surveyor flywheel switchyard");
        assert_eq!(
            names("\n[roles.design]\n\n[roles.coordinator]\n"),
            "design coordinator surveyor flywheel switchyard"
        );
        assert_eq!(
            names("\n[roles.flywheel]\n\n[roles.coordinator]\n"),
            "flywheel coordinator surveyor switchyard"
        );
        assert_eq!(
            names("\n[roles.coordinator]\nmay = [\"workflows\"]\n\n[roles.switchyard]\n"),
            "coordinator switchyard surveyor flywheel"
        );
    }

    #[test]
    fn parks_stale_hours_defaults_to_4_and_0_fails_the_load() {
        let full = testing::text("yard.db");
        let config = Config::parse(&full, Path::new("")).unwrap();
        assert_eq!(config.parks.stale_hours, 4);
        let omitted: String = full
            .lines()
            .filter(|line| !line.starts_with("stale_hours"))
            .map(|line| format!("{line}\n"))
            .collect();
        assert!(!omitted.contains("\nstale_hours"), "the key is removed");
        let config = Config::parse(&omitted, Path::new("")).unwrap();
        assert_eq!(config.parks.stale_hours, 4, "omitted key");
        let mut in_parks = false;
        let no_table: String = full
            .lines()
            .filter(|line| {
                in_parks = match (*line == "[parks]", line.is_empty()) {
                    (true, _) => true,
                    (_, true) => false,
                    _ => in_parks,
                };
                !in_parks
            })
            .map(|line| format!("{line}\n"))
            .collect();
        assert!(!no_table.contains("[parks]"), "the table is removed");
        let config = Config::parse(&no_table, Path::new("")).unwrap();
        assert_eq!(config.parks.stale_hours, 4, "omitted table");
        let set = full.replace("stale_hours = 4", "stale_hours = 6");
        let config = Config::parse(&set, Path::new("")).unwrap();
        assert_eq!(config.parks.stale_hours, 6);
        let zero = full.replace("stale_hours = 4", "stale_hours = 0");
        let error = Config::parse(&zero, Path::new("")).unwrap_err().to_string();
        assert!(error.contains("stale_hours"), "{error}");
    }

    #[test]
    fn parks_absent_minutes_defaults_to_30_and_0_fails_the_load() {
        let full = testing::text("yard.db");
        let config = Config::parse(&full, Path::new("")).unwrap();
        assert_eq!(config.parks.absent_minutes, 30);
        let set = full.replace("absent_minutes = 30", "absent_minutes = 10");
        let config = Config::parse(&set, Path::new("")).unwrap();
        assert_eq!(config.parks.absent_minutes, 10);
        let zero = full.replace("absent_minutes = 30", "absent_minutes = 0");
        let error = Config::parse(&zero, Path::new("")).unwrap_err().to_string();
        assert!(error.contains("absent_minutes"), "{error}");
    }

    #[test]
    fn merge_lock_lease_secs_defaults_to_60_and_takes_60_to_600() {
        let full = testing::text("yard.db");
        let config = Config::parse(&full, Path::new("")).unwrap();
        assert_eq!(config.merge_lock_lease(), Duration::from_secs(60));
        for (secs, ok) in [
            (15, false),
            (59, false),
            (60, true),
            (600, true),
            (601, false),
        ] {
            let text = full.replace(
                "merge_lock_lease_secs = 60",
                &format!("merge_lock_lease_secs = {secs}"),
            );
            match Config::parse(&text, Path::new("")) {
                Ok(config) => assert!(ok && config.merge_lock_lease_secs == secs, "{secs}"),
                Err(error) => {
                    assert!(
                        !ok && error.to_string().contains("merge_lock_lease_secs"),
                        "{secs}"
                    )
                }
            }
        }
    }

    #[test]
    fn dispatch_stop_after_defaults_to_5_and_takes_2_to_50() {
        let full = testing::text("yard.db");
        let config = Config::parse(&full, Path::new("")).unwrap();
        assert_eq!(config.dispatch_stop_after, 5);
        for (after, ok) in [(1, false), (2, true), (50, true), (51, false)] {
            let text = format!("dispatch_stop_after = {after}\n{full}");
            match Config::parse(&text, Path::new("")) {
                Ok(config) => assert!(ok && config.dispatch_stop_after == after, "{after}"),
                Err(error) => assert!(
                    !ok && error.to_string().contains("dispatch_stop_after"),
                    "{after}: {error}"
                ),
            }
        }
    }

    #[test]
    fn store_wait_days_defaults_to_90_and_takes_1_to_90() {
        let full = testing::text("yard.db");
        let config = Config::parse(&full, Path::new("")).unwrap();
        assert_eq!(config.store.wait_days, 90);
        for (days, ok) in [(0, false), (1, true), (30, true), (90, true), (91, false)] {
            let text = full.replace("wait_days = 90", &format!("wait_days = {days}"));
            match Config::parse(&text, Path::new("")) {
                Ok(config) => assert!(ok && config.store.wait_days == days, "{days}"),
                Err(error) => assert!(!ok && error.to_string().contains("wait_days"), "{days}"),
            }
        }
    }

    #[test]
    fn store_github_call_days_defaults_to_30_and_is_at_least_1() {
        let full = testing::text("yard.db");
        let config = Config::parse(&full, Path::new("")).unwrap();
        assert_eq!(config.store.github_call_days, 30);
        let set = full.replace("github_call_days = 30", "github_call_days = 7");
        let config = Config::parse(&set, Path::new("")).unwrap();
        assert_eq!(config.store.github_call_days, 7);
        let zero = full.replace("github_call_days = 30", "github_call_days = 0");
        let error = Config::parse(&zero, Path::new("")).unwrap_err().to_string();
        assert!(error.contains("github_call_days"), "{error}");
    }

    #[test]
    fn service_backup_retry_secs_is_at_least_1() {
        let full = testing::text("yard.db");
        assert!(full.contains("backup_retry_secs = 300"));
        let zero = full.replace("backup_retry_secs = 300", "backup_retry_secs = 0");
        let error = Config::parse(&zero, Path::new("")).unwrap_err().to_string();
        assert!(error.contains("backup_retry_secs"), "{error}");
        let one = full.replace("backup_retry_secs = 300", "backup_retry_secs = 1");
        assert_eq!(
            Config::parse(&one, Path::new(""))
                .unwrap()
                .service
                .backup_retry_secs,
            1
        );
    }

    #[test]
    fn owner_once_days_defaults_to_7_and_is_at_least_1() {
        let full = testing::text("yard.db");
        assert_eq!(
            Config::parse(&full, Path::new("")).unwrap().owner.once_days,
            7
        );
        let set = format!("{full}\n[owner]\nonce_days = 3\n");
        assert_eq!(
            Config::parse(&set, Path::new("")).unwrap().owner.once_days,
            3
        );
        let zero = format!("{full}\n[owner]\nonce_days = 0\n");
        let error = Config::parse(&zero, Path::new("")).unwrap_err();
        assert!(error.to_string().contains("once_days"), "{error}");
    }

    #[test]
    fn two_roles_listing_one_park_reason_fail_the_load_naming_both() {
        let full = testing::text("yard.db");
        let text = full
            + "\n[roles.flywheel]\nparks = [\"ci_failed\", \"round_limit\"]\n\
               \n[roles.surveyor]\nparks = [\"round_limit\"]\n";
        let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
        assert!(error.contains("round_limit"), "{error}");
        assert!(error.contains("[roles.flywheel]"), "{error}");
        assert!(error.contains("[roles.surveyor]"), "{error}");
    }

    #[test]
    fn park_routing_reads_parks_lists_and_workflows_holders_in_file_order() {
        let full = testing::text("yard.db");
        let text = full.clone()
            + "\n[roles.zeta]\nmay = [\"workflows\"]\nparks = [\"ci_failed\"]\n\
               \n[roles.alpha]\nmay = [\"workflows\"]\n";
        let routing = Config::parse(&text, Path::new("")).unwrap().park_routing();
        assert_eq!(
            routing.roles,
            ["zeta", "alpha", "surveyor", "flywheel", "switchyard"]
        );
        assert_eq!(routing.workflows, ["zeta", "alpha", "switchyard"]);
        assert_eq!(routing.parks["ci_failed"], "zeta");
        let before =
            full.clone() + "\n[roles.coordinator]\nmay = [\"workflows\"]\n\n[roles.switchyard]\n";
        let routing = Config::parse(&before, Path::new(""))
            .unwrap()
            .park_routing();
        assert_eq!(routing.workflows, ["coordinator", "switchyard"]);
        let default = Config::parse(&testing::text("yard.db"), Path::new(""))
            .unwrap()
            .park_routing();
        assert_eq!(default.workflows, ["switchyard"]);
    }

    #[test]
    fn a_role_name_outside_the_plain_charset_or_reserved_is_refused() {
        let full = testing::text("yard.db");
        for name in [
            "\"design team\"",
            "\"worker:mac\"",
            "\"\"",
            "Design",
            "owner",
            "admin",
            "all",
            "yardd",
        ] {
            let text = format!("{full}\n[roles.{name}]\n");
            let error = Config::parse(&text, Path::new("")).unwrap_err();
            assert!(
                error.to_string().contains("a role name is"),
                "{name}: {error}"
            );
        }
        for name in ["code-review_2", "1st", "_triage"] {
            let text = format!("{full}\n[roles.{name}]\n");
            assert!(Config::parse(&text, Path::new("")).is_ok(), "{name}");
        }
    }

    #[test]
    fn a_role_or_repo_name_too_long_for_a_left_out_line_is_refused() {
        let full = testing::text("yard.db");
        let role = "r".repeat(MAX_NAME_BYTES + 1);
        let error = Config::parse(&format!("{full}\n[roles.{role}]\n"), Path::new("")).unwrap_err();
        assert!(error.to_string().contains("at most 64 bytes"), "{error}");
        let role = "r".repeat(MAX_NAME_BYTES);
        assert!(Config::parse(&format!("{full}\n[roles.{role}]\n"), Path::new("")).is_ok());
        let repo = format!("example/{}", "w".repeat(MAX_REPO_BYTES));
        let text =
            format!("{full}\n[repos.\"{repo}\"]\nbase_branch = \"main\"\ncheck = \"true\"\n");
        let error = Config::parse(&text, Path::new("")).unwrap_err();
        assert!(
            error.to_string().contains("a repo name is at most"),
            "{error}"
        );
    }

    #[test]
    fn identity_defaults_to_off_and_refuses_on_and_unknown_values() {
        let full = testing::text("yard.db");
        let text = &full[..full.find("\n# Optional: who is asking").unwrap()];
        let config = Config::parse(text, Path::new("etc")).unwrap();
        assert_eq!(config.identity, Identity::default());
        let example = Config::parse(&full, Path::new("etc")).unwrap();
        assert_eq!(example.identity, Identity::default());
        assert_eq!(config.identity.enforce, Enforce::Off);
        assert_eq!(
            (
                config.identity.role_token_days,
                config.identity.worker_token_days
            ),
            (90, 30)
        );
        assert_eq!(config.client.token_file, None);

        let with = |table: &str| Config::parse(&format!("{text}\n{table}"), Path::new("etc"));
        let warn = with("[identity]\nenforce = \"warn\"\nrole_token_days = 7\n").unwrap();
        assert_eq!(warn.identity.enforce, Enforce::Warn);
        assert_eq!(warn.identity.role_token_days, 7);
        let fortnight = with("[identity]\nworker_token_days = 14\n").unwrap();
        assert_eq!(fortnight.identity.worker_token_days, 14);
        let short = with("[identity]\nworker_token_days = 13\n").unwrap_err();
        assert!(short.to_string().contains("under 14"), "{short}");
        for bad in [
            "enforce = \"strict\"",
            "enforce = \"Off\"",
            "token_days = 3",
            "worker_token_days = 13",
        ] {
            assert!(with(&format!("[identity]\n{bad}\n")).is_err(), "{bad}");
        }
        let client = with("[client]\ntoken_file = \"surveyor.token\"\n").unwrap();
        assert_eq!(
            client.client.token_file,
            Some(PathBuf::from("etc/surveyor.token"))
        );
    }

    #[test]
    fn an_origin_is_written_as_a_browser_writes_it() {
        for (text, origin, host) in [
            (
                "https://Box.example:443",
                "https://box.example",
                "box.example",
            ),
            ("http://box:80", "http://box", "box"),
            ("https://box:80", "https://box:80", "box:80"),
            ("http://box:8080", "http://box:8080", "box:8080"),
            ("http://[::1]:7878", "http://[::1]:7878", "[::1]:7878"),
            ("https://[0:0:0:0:0:0:0:1]:443", "https://[::1]", "[::1]"),
        ] {
            let want = Some((origin.to_string(), host.to_string()));
            assert_eq!(canonical_origin(text), want, "{text}");
        }
    }

    #[test]
    fn the_triage_role_needs_room_for_its_instructions() {
        let text = testing::text("yard.db");
        let small = format!("{text}\n[roles.surveyor]\nsubject_max_bytes = 4000\n");
        let error = Config::parse(&small, Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("[roles.surveyor] subject_max_bytes is 4000"),
            "{error}"
        );
        // Another role keeps the general least.
        let other = format!("{text}\n[roles.flywheel]\nsubject_max_bytes = 4000\n");
        Config::parse(&other, Path::new("")).unwrap();
    }

    /// parks.md section 2: each repo's `import.triage` reaches the park
    /// routing, surveyor when the repo sets none.
    #[test]
    fn park_routing_carries_each_repos_import_triage() {
        let text = testing::text("yard.db");
        let config = Config::parse(&text, Path::new("")).unwrap();
        assert_eq!(
            config.park_routing().repo_triage["example/widgets"],
            "surveyor"
        );
        let named = format!("{text}\n[repos.\"example/widgets\".import]\ntriage = \"flywheel\"\n");
        let config = Config::parse(&named, Path::new("")).unwrap();
        assert_eq!(
            config.park_routing().repo_triage["example/widgets"],
            "flywheel"
        );
    }

    #[test]
    fn the_triage_role_is_surveyor_unless_console_names_a_configured_role() {
        let text = testing::text("yard.db");
        let config = Config::parse(&text, Path::new("")).unwrap();
        assert_eq!(config.triage(), "surveyor");
        assert_eq!(config.park_routing().triage, "surveyor");
        let on = format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n");
        let named = format!("{on}triage = \"flywheel\"\n");
        let config = Config::parse(&named, Path::new("")).unwrap();
        assert_eq!(config.park_routing().triage, "flywheel");
        let unknown = format!("{on}triage = \"nobody\"\n");
        let error = Config::parse(&unknown, Path::new("")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("triage \"nobody\" is not a configured role"),
            "{error}"
        );
    }

    #[test]
    fn the_idle_sweep_is_off_unless_idle_close_days_is_set() {
        let text = testing::text("yard.db");
        let none = Config::parse(&text, Path::new("")).unwrap();
        assert_eq!(none.idle_close_days(), 0, "no console section");
        let on = format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n");
        let omitted = Config::parse(&on, Path::new("")).unwrap();
        assert_eq!(omitted.idle_close_days(), 0, "console without the key");
        let set = format!("{on}idle_close_days = 14\n");
        let config = Config::parse(&set, Path::new("")).unwrap();
        assert_eq!(config.idle_close_days(), 14, "an explicit value is kept");
    }

    #[test]
    fn alerts_name_configured_roles_and_wait_at_least_a_minute_for_the_owner() {
        let text = testing::text("yard.db");
        let alerts = Config::parse(&text, Path::new(""))
            .unwrap()
            .park_routing()
            .alerts;
        assert_eq!(alerts.host, "switchyard");
        assert_eq!(alerts.github_repo, "switchyard");
        assert_eq!(alerts.ci_queued, "switchyard");
        assert_eq!(alerts.token_cap, "flywheel");
        assert_eq!(alerts.activation_failed, "switchyard");
        assert_eq!(alerts.owner_after_minutes, 60);
        let set = format!(
            "{text}\n[roles.machines]\n\n[alerts]\nhost = \"machines\"\ntoken_cap = \"surveyor\"\n\
             owner_after_minutes = 5\n"
        );
        let alerts = Config::parse(&set, Path::new("")).unwrap().alerts;
        assert_eq!(
            (
                alerts.host.as_str(),
                alerts.token_cap.as_str(),
                alerts.owner_after_minutes
            ),
            ("machines", "surveyor", 5)
        );
        for key in [
            "host",
            "github_repo",
            "ci_queued",
            "token_cap",
            "activation_failed",
        ] {
            let bad = format!("{text}\n[alerts]\n{key} = \"nobody\"\n");
            let error = Config::parse(&bad, Path::new("")).unwrap_err().to_string();
            assert!(
                error.contains(&format!(
                    "[alerts] {key} = \"nobody\" names no configured role"
                )),
                "{error}"
            );
        }
        let zero = format!("{text}\n[alerts]\nowner_after_minutes = 0\n");
        let error = Config::parse(&zero, Path::new("")).unwrap_err().to_string();
        assert!(error.contains("owner_after_minutes is 0"), "{error}");
    }

    #[test]
    fn yardd_replies_to_names_a_role_and_the_diff_cut_is_at_least_20_lines() {
        let text = testing::text("yard.db");
        let routing = Config::parse(&text, Path::new("")).unwrap().park_routing();
        assert_eq!(routing.yardd_replies_to, None);
        assert_eq!(routing.workflow_diff_max_lines, 200);
        let console =
            |more: &str| format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n{more}");
        let set = console("yardd_replies_to = \"flywheel\"\nworkflow_diff_max_lines = 20\n");
        let routing = Config::parse(&set, Path::new("")).unwrap().park_routing();
        assert_eq!(routing.yardd_replies_to.as_deref(), Some("flywheel"));
        assert_eq!(routing.workflow_diff_max_lines, 20);
        let error = Config::parse(&console("yardd_replies_to = \"nobody\"\n"), Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(error.contains("[console] yardd_replies_to"), "{error}");
        let error = Config::parse(&console("workflow_diff_max_lines = 19\n"), Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(error.contains("workflow_diff_max_lines"), "{error}");
    }

    #[test]
    fn quota_warn_pct_defaults_to_20_and_is_set_from_1_to_100() {
        let text = testing::text("yard.db");
        assert_eq!(
            Config::parse(&text, Path::new(""))
                .unwrap()
                .quota_warn_pct(),
            20
        );
        let console =
            |more: &str| format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n{more}");
        assert_eq!(
            Config::parse(&console(""), Path::new(""))
                .unwrap()
                .quota_warn_pct(),
            20
        );
        for pct in [1, 35, 100] {
            let set = console(&format!("quota_warn_pct = {pct}\n"));
            assert_eq!(
                Config::parse(&set, Path::new("")).unwrap().quota_warn_pct(),
                pct
            );
        }
        for pct in [0, 101] {
            let error = Config::parse(
                &console(&format!("quota_warn_pct = {pct}\n")),
                Path::new(""),
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains("[console] quota_warn_pct is"), "{error}");
            assert!(error.contains("1 to 100"), "{error}");
        }
    }

    #[test]
    fn silent_minutes_defaults_to_120_and_is_set_from_10_to_1440() {
        let text = testing::text("yard.db");
        assert_eq!(
            Config::parse(&text, Path::new(""))
                .unwrap()
                .silent_minutes(),
            120
        );
        let console =
            |more: &str| format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n{more}");
        assert_eq!(
            Config::parse(&console(""), Path::new(""))
                .unwrap()
                .silent_minutes(),
            120
        );
        for minutes in [10, 45, 1440] {
            let set = console(&format!("silent_minutes = {minutes}\n"));
            assert_eq!(
                Config::parse(&set, Path::new("")).unwrap().silent_minutes(),
                minutes
            );
        }
        for minutes in [0, 9, 1441] {
            let error = Config::parse(
                &console(&format!("silent_minutes = {minutes}\n")),
                Path::new(""),
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains("[console] silent_minutes is"), "{error}");
            assert!(error.contains("10 to 1440"), "{error}");
        }
    }

    #[test]
    fn start_command_is_kept_from_the_file_and_none_by_default() {
        let text = testing::text("yard.db");
        assert_eq!(
            Config::parse(&text, Path::new("")).unwrap().start_command(),
            None
        );
        let console =
            |more: &str| format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n{more}");
        assert_eq!(
            Config::parse(&console(""), Path::new(""))
                .unwrap()
                .start_command(),
            None
        );
        let set = console("start_command = \"systemctl --user start yardd\"\n");
        assert_eq!(
            Config::parse(&set, Path::new("")).unwrap().start_command(),
            Some("systemctl --user start yardd")
        );
    }

    #[test]
    fn file_settings_default_and_a_host_that_is_not_bare_stops_the_load() {
        let text = testing::text("yard.db");
        let on = format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n");
        let config = Config::parse(&on, Path::new("")).unwrap();
        let console = config.console.clone().unwrap();
        assert_eq!(console.file_script_hosts, vec!["cdnjs.cloudflare.com"]);
        assert_eq!(console.file_kinds.len(), 11);
        let limits = config.file_limits();
        assert_eq!(
            (limits.max_bytes, limits.max_total),
            (10_000_000, 5_000_000_000)
        );
        let set = format!(
            "{on}file_max_bytes = 5\nfile_kinds = [\"png\", \"html\"]\n\
             file_script_hosts = [\"cdnjs.cloudflare.com\", \"xn--bcher-kva.example\", \"a-1.b2.io\"]\n"
        );
        let limits = Config::parse(&set, Path::new("")).unwrap().file_limits();
        assert_eq!((limits.max_bytes, limits.kinds.len()), (5, 2));
        let empty = format!("{on}file_script_hosts = []\n");
        assert!(
            Config::parse(&empty, Path::new(""))
                .unwrap()
                .file_script_hosts()
                .is_empty()
        );
        let kind = format!("{on}file_kinds = [\"exe\"]\n");
        let error = Config::parse(&kind, Path::new("")).unwrap_err().to_string();
        assert!(error.contains("not a kind"), "{error}");
        for bad in [
            "CDN.example.com",
            "cdn.example.com.",
            "localhost",
            "127.0.0.1",
            "[::1]",
            "::1",
            "bücher.example",
            "",
            "cdn .example.com",
            " cdn.example.com",
            "*.example.com",
            "cdn.example.com:443",
            "https://cdn.example.com",
            "cdn.example.com/x",
            "-a.example.com",
            "a-.example.com",
            "a..example.com",
        ] {
            let hosts = format!("{on}file_script_hosts = [{bad:?}]\n");
            let error = Config::parse(&hosts, Path::new(""))
                .unwrap_err()
                .to_string();
            assert!(error.contains("not a bare host name"), "{bad:?}: {error}");
        }
        let long = format!("{}.com", "a".repeat(64));
        assert!(check_host_name(&long).is_err());
        let longest = vec!["a".repeat(63); 4].join(".");
        assert!(check_host_name(&longest).is_err(), "255 characters");
    }

    #[test]
    fn push_hosts_default_and_push_contact_is_a_mailto_or_https_or_nothing() {
        let text = testing::text("yard.db");
        let on = format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n");
        let console = Config::parse(&on, Path::new("")).unwrap().console.unwrap();
        assert_eq!(console.push_hosts, DEFAULT_PUSH_HOSTS);
        assert_eq!(console.push_contact, None);
        for good in ["mailto:ops@example.com", "https://example.com/contact"] {
            let set = format!("{on}push_contact = {good:?}\npush_hosts = [\"push.example.com\"]\n");
            let console = Config::parse(&set, Path::new("")).unwrap().console.unwrap();
            assert_eq!(console.push_contact.as_deref(), Some(good));
            assert_eq!(console.push_hosts, ["push.example.com"]);
        }
        for bad in [
            "ops@example.com",
            "http://example.com",
            "mailto:nobody",
            "mailto:a b@c.d",
            "",
        ] {
            let set = format!("{on}push_contact = {bad:?}\n");
            let error = Config::parse(&set, Path::new("")).unwrap_err().to_string();
            assert!(error.contains("[console] push_contact"), "{bad:?}: {error}");
        }
        let hosts = format!("{on}push_hosts = [\"https://push.example.com\"]\n");
        assert!(Config::parse(&hosts, Path::new("")).is_err());
    }

    #[test]
    fn the_upload_floor_is_the_service_hosts_not_a_workers() {
        let mut config = Config::parse(&testing::text("/data/yard.db"), Path::new("")).unwrap();
        let disk = |gb| crate::gauges::DiskFloor {
            path: PathBuf::from("/data"),
            min_free_gb: gb,
        };
        let host = |token: Option<&str>, gb| Host {
            worker_token: token.map(PathBuf::from),
            disks: vec![disk(gb)],
            ..config.hosts["lane-host"].clone()
        };
        let service = host(None, 20);
        let worker = host(Some("keys/other.token"), 0);
        config.hosts.insert("a-service".into(), service);
        config.hosts.insert("z-worker".into(), worker);
        assert_eq!(config.file_limits().floor_bytes, 20_000_000_000);
    }

    /// Each host that runs in `yardd` gives its own `test_threads`, 4 when
    /// it sets none; a host the config does not list has the default
    /// (worker.md section 6c).
    #[test]
    fn a_hosts_test_threads_is_its_own_with_a_default_of_four() {
        let text = testing::text("yard.db");
        let config = Config::parse(&text, Path::new("")).unwrap();
        assert_eq!(Host::test_threads_of(&config, "lane-host"), 4);
        assert_eq!(Host::test_threads_of(&config, "unlisted"), 4);
        let set = text.replacen(
            "[hosts.lane-host]\n",
            "[hosts.lane-host]\ntest_threads = 0\n",
            1,
        );
        assert_ne!(set, text);
        let config = Config::parse(&set, Path::new("")).unwrap();
        assert_eq!(Host::test_threads_of(&config, "lane-host"), 0);
    }

    #[test]
    fn the_owners_time_zone_is_a_name_or_absent() {
        let text = testing::text("yard.db");
        let console =
            |more: &str| format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n{more}");
        let zone = |line: &str| {
            Config::parse(&console(line), Path::new(""))
                .unwrap()
                .console
                .unwrap()
                .time_zone
        };
        assert_eq!(zone(""), None);
        assert_eq!(
            zone("time_zone = \"Europe/Berlin\"\n").as_deref(),
            Some("Europe/Berlin")
        );
    }

    #[test]
    fn the_console_is_off_unless_listen_is_set_and_listens_on_loopback_only() {
        let text = testing::text("yard.db");
        assert_eq!(Config::parse(&text, Path::new("")).unwrap().console, None);

        let on = format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n");
        let console = Config::parse(&on, Path::new("")).unwrap().console.unwrap();
        assert_eq!(console.listen.to_string(), "127.0.0.1:7878");
        let six = format!("{text}\n[console]\nlisten = \"[::1]:7878\"\n");
        assert!(Config::parse(&six, Path::new("")).is_ok());

        for addr in ["0.0.0.0:7878", "100.64.0.1:7878", "[::]:7878"] {
            let off = format!("{text}\n[console]\nlisten = \"{addr}\"\n");
            let error = Config::parse(&off, Path::new("")).unwrap_err();
            assert!(
                error.to_string().contains("is not a loopback address"),
                "{error}"
            );
        }
        let junk = format!("{text}\n[console]\nlisten = \"localhost\"\n");
        assert!(Config::parse(&junk, Path::new("")).is_err());

        let origin = format!("{on}origin = \"https://Box.example.ts.net\"\n");
        let console = Config::parse(&origin, Path::new(""))
            .unwrap()
            .console
            .unwrap();
        assert_eq!(
            console.origin.as_deref(),
            Some("https://Box.example.ts.net")
        );
        for bad in [
            "box.example",
            "https://",
            "https://box/x",
            "ftp://box",
            "https://:443",
            "https://box:abc",
            "https://box:99999",
            "https://box:0",
            "https://box:",
            "https://u@box",
            "https://[nothost]",
            "https://box:1:2",
            "https://..",
            "https://box..example",
            "https://-box",
            "https://box-.example",
            "https://box.",
        ] {
            let bad = format!("{on}origin = \"{bad}\"\n");
            let error = Config::parse(&bad, Path::new("")).unwrap_err();
            assert!(
                error.to_string().contains("is not a scheme and host"),
                "{error}"
            );
        }
    }

    #[test]
    fn enforce_on_is_refused_while_yardd_runs_jobs_in_process() {
        let on = testing::text("yard.db").replacen("enforce = \"off\"", "enforce = \"on\"", 1);
        assert!(on.contains("enforce = \"on\""));
        let error = Config::parse(&on, Path::new("etc")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("while yardd runs jobs and checks as its own children"),
            "{error}"
        );
        // The same through `load`, which is what yardd and the CLI call.
        let dir = crate::testing::temp_path("enforce");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yard.toml");
        std::fs::write(&path, &on).unwrap();
        assert!(matches!(
            Config::load(&path),
            Err(ConfigError::Parse { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);

        // Its jobs in a worker: `on` loads.
        let worker = on
            .replacen(
                "builds = 1\n",
                "builds = 1\nworker_token = \"keys/lane.token\"\n",
                1,
            )
            .replacen(
                "[service]\n",
                "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
                1,
            );
        let config = Config::parse(&worker, Path::new("etc")).unwrap();
        assert_eq!(config.identity.enforce, Enforce::On);
    }

    #[test]
    fn a_worker_lease_under_two_minutes_is_refused() {
        let text = testing::text("yard.db").replacen(
            "worker_lease_secs = 7200\n",
            "worker_lease_secs = 119\n",
            1,
        );
        let error = Config::parse(&text, Path::new("etc")).unwrap_err();
        assert!(error.to_string().contains("at least 120"), "{error}");
        let text = text.replacen("= 119", "= 120", 1);
        let config = Config::parse(&text, Path::new("etc")).unwrap();
        assert_eq!(config.service.worker_lease_secs, 120);
    }

    #[test]
    fn a_worker_token_is_read_against_the_file_and_needs_worker_listen() {
        let text = testing::text("yard.db");
        let config = Config::parse(&text, Path::new("etc")).unwrap();
        assert_eq!(config.service.worker_listen, None);
        let token = text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        );
        let error = Config::parse(&token, Path::new("etc")).unwrap_err();
        assert!(
            error.to_string().contains(
                "host lane-host has a worker_token but [service] worker_listen is missing"
            ),
            "{error}"
        );
        let listen = token.replacen(
            "backup_keep = 24\n",
            "backup_keep = 24\nworker_listen = \"127.0.0.1:7879\"\n",
            1,
        );
        let config = Config::parse(&listen, Path::new("etc")).unwrap();
        assert_eq!(
            config.hosts["lane-host"].worker_token,
            Some(PathBuf::from("etc/keys/lane.token"))
        );
        assert_eq!(
            config
                .service
                .worker_listen
                .map(|addr| addr.to_string())
                .as_deref(),
            Some("127.0.0.1:7879")
        );
    }

    #[test]
    fn tickets_unknown_filer_is_required_and_must_name_a_role() {
        let full = testing::text("yard.db");
        let config = Config::parse(&full, Path::new("")).unwrap();
        assert_eq!(config.tickets.unknown_filer, "surveyor");
        assert_eq!(config.park_routing().unknown_filer, "surveyor");
        let line = "[tickets]\nunknown_filer = \"surveyor\"\ntitle_max = 80\n";
        assert!(full.contains(line));
        let absent = full.replacen(line, "", 1);
        let error = Config::parse(&absent, Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(error.contains("[tickets] unknown_filer"), "{error}");
        let empty = full.replacen(line, "[tickets]\n", 1);
        let error = Config::parse(&empty, Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(error.contains("[tickets] unknown_filer"), "{error}");
        for name in ["nobody", "owner", "admin"] {
            let text = full.replacen(
                "unknown_filer = \"surveyor\"",
                &format!("unknown_filer = \"{name}\""),
                1,
            );
            let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
            assert!(error.contains("[tickets] unknown_filer"), "{error}");
        }
        let added = full.replacen(
            "unknown_filer = \"surveyor\"",
            "unknown_filer = \"triage\"",
            1,
        ) + "\n[roles.triage]\n";
        let config = Config::parse(&added, Path::new("")).unwrap();
        assert_eq!(config.park_routing().unknown_filer, "triage");
    }

    #[test]
    fn tickets_title_max_loads_and_defaults_to_80() {
        let full = testing::text("yard.db");
        assert!(full.contains("\ntitle_max = 80\n"));
        let absent = full.replacen("\ntitle_max = 80\n", "\n", 1);
        let config = Config::parse(&absent, Path::new("")).unwrap();
        assert_eq!(config.tickets.title_max, 80);
        let set = full.replacen("\ntitle_max = 80\n", "\ntitle_max = 60\n", 1);
        let config = Config::parse(&set, Path::new("")).unwrap();
        assert_eq!(config.tickets.title_max, 60);
        for bad in ["0", "1"] {
            let text = full.replacen("\ntitle_max = 80\n", &format!("\ntitle_max = {bad}\n"), 1);
            let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
            assert!(error.contains("[tickets] title_max"), "{error}");
        }
        let two = full.replacen("\ntitle_max = 80\n", "\ntitle_max = 2\n", 1);
        assert_eq!(
            Config::parse(&two, Path::new(""))
                .unwrap()
                .tickets
                .title_max,
            2
        );
    }

    #[test]
    fn an_app_takes_exactly_one_of_key_path_and_key_credential() {
        let base = testing::text("yard.db");
        let credential = base.replacen(
            "key_path = \"keys/agents.pem\"",
            "key_credential = \"agents.pem\"",
            1,
        );
        let config = Config::parse(&credential, Path::new("etc")).unwrap();
        assert_eq!(config.github.agents.key_path, None);
        assert_eq!(
            config.github.agents.key_credential.as_deref(),
            Some("agents.pem")
        );
        let both = base.replacen(
            "key_path = \"keys/agents.pem\"",
            "key_path = \"keys/agents.pem\"\nkey_credential = \"agents.pem\"",
            1,
        );
        let neither = base.replacen("key_path = \"keys/reviewer.pem\"\n", "", 1);
        let a_path = base.replacen(
            "key_path = \"keys/agents.pem\"",
            "key_credential = \"../agents.pem\"",
            1,
        );
        for (text, table) in [(both, "agents"), (neither, "reviewer"), (a_path, "agents")] {
            let error = Config::parse(&text, Path::new("etc")).unwrap_err();
            assert!(
                error.to_string().contains(&format!("[github.{table}]")),
                "{error}"
            );
        }
    }

    #[test]
    fn a_missing_key_is_an_error() {
        let text = testing::text("yard.db").replacen("check = \"cargo test\"\n", "", 1);
        let error = Config::parse(&text, Path::new("")).unwrap_err();
        assert!(
            error.to_string().contains("missing field `check`"),
            "{error}"
        );
    }

    /// The example is the box's: its host has a worker token and yardd a
    /// worker listener, so no job runs as yardd's user (D-62-1 4).
    #[test]
    fn the_example_gives_the_box_host_a_worker_token() {
        let config = Config::load(Path::new("yard.example.toml")).unwrap();
        assert!(config.remote(&config.service.host));
        assert!(config.service.worker_listen.is_some());
    }

    #[test]
    fn load_makes_every_path_absolute_against_the_files_dir() {
        // Tests run in the crate dir, so this path is relative.
        let config = Config::load(Path::new("yard.example.toml")).unwrap();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let jobs = &config.jobs;
        for (path, relative) in [
            (&config.database, "yard.db"),
            (&config.clones, "clones"),
            (&config.worktrees, "worktrees"),
            (
                config.github.agents.key_path.as_ref().unwrap(),
                "keys/agents.pem",
            ),
            (
                config.github.reviewer.key_path.as_ref().unwrap(),
                "keys/reviewer.pem",
            ),
            (&jobs.state, "jobs"),
            (&jobs.briefs, "briefs"),
            (&jobs.check_tmp, "tmp"),
            (&config.service.socket, "yardd.sock"),
            (&config.service.backup_dir, "backups"),
        ] {
            assert!(path.is_absolute(), "{}", path.display());
            assert_eq!(*path, dir.join(relative));
        }
    }

    /// repos.md, "A repo's own briefs": a repo's `briefs` resolves beside
    /// the config as `[jobs] briefs` does, and only that repo's jobs read it.
    #[test]
    fn a_repos_briefs_resolves_as_jobs_briefs_does_for_that_repo_only() {
        let dir = crate::testing::TempDir::new("config", "repo-briefs");
        let text = testing::text("yard.db").replacen(
            "[repos.\"example/widgets\"]\n",
            "[repos.\"example/widgets\"]\nbriefs = \"widgets-briefs\"\n",
            1,
        );
        let path = dir.join("yard.toml");
        std::fs::write(&path, text).unwrap();
        let config = Config::load(&path).unwrap();
        let own = config.briefs_for("example/widgets");
        assert_eq!(own.shared, config.jobs.briefs);
        assert_eq!(own.own, Some(dir.join("widgets-briefs")));
        assert_eq!(config.briefs_for("other/repo").own, None);
    }

    /// descriptions.md section 7: `[jobs] templates` and a repo's own
    /// `ticket_template` and `pr_template` load, the repo's winning per
    /// file; a missing file, an unknown placeholder or a `pr.md` without
    /// `{link}` fails the load, naming the file.
    #[test]
    fn the_templates_load_and_a_bad_one_fails_naming_its_file() {
        let dir = crate::testing::TempDir::new("config", "templates");
        let with = |jobs: &str, repo: &str| {
            let text = testing::text("yard.db")
                .replacen("[jobs]\n", &format!("[jobs]\n{jobs}"), 1)
                .replacen(
                    "[repos.\"example/widgets\"]\n",
                    &format!("[repos.\"example/widgets\"]\n{repo}"),
                    1,
                );
            let path = dir.join("yard.toml");
            std::fs::write(&path, text).unwrap();
            Config::load(&path)
        };
        // None named and no `templates/` beside the config: the shipped ones.
        let config = with("", "").unwrap();
        assert_eq!(config.templates, crate::templates::Templates::default());

        std::fs::create_dir_all(dir.join("t")).unwrap();
        std::fs::write(dir.join("t/ticket.md"), "## Why\n").unwrap();
        std::fs::write(dir.join("t/pr.md"), "{link}\n\n{changed}\n").unwrap();
        std::fs::write(dir.join("own.md"), "{link}\n\n{problem}\n").unwrap();
        let config = with("templates = \"t\"\n", "pr_template = \"own.md\"\n").unwrap();
        let templates = &config.templates;
        assert_eq!(templates.ticket(Some("example/widgets")), "## Why\n");
        assert_eq!(
            *templates.pr("example/widgets"),
            crate::templates::PrTemplate::parse("{link}\n\n{problem}\n").unwrap()
        );
        assert_eq!(*templates.pr("other/repo"), templates.pr);

        let error = with("templates = \"none\"\n", "").unwrap_err().to_string();
        assert!(error.contains("none/ticket.md"), "{error}");
        let error = with("templates = \"t\"\n", "ticket_template = \"gone.md\"\n")
            .unwrap_err()
            .to_string();
        assert!(error.contains("gone.md"), "{error}");
        std::fs::write(dir.join("own.md"), "{link}\n\n{summary}\n").unwrap();
        let error = with("templates = \"t\"\n", "pr_template = \"own.md\"\n")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("own.md") && error.contains("unknown placeholder {summary}"),
            "{error}"
        );
        std::fs::write(dir.join("t/pr.md"), "## Problem\n\n{problem}\n").unwrap();
        let error = with("templates = \"t\"\n", "").unwrap_err().to_string();
        assert!(
            error.contains("t/pr.md") && error.contains("no {link}"),
            "{error}"
        );
    }

    #[test]
    fn load_names_the_file_it_could_not_read() {
        let error = Config::load(Path::new("no-such-dir/yard.toml")).unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with("config no-such-dir/yard.toml: ")
        );
    }

    const DISPLAY_BODY: &str = "[models]\ndiagnose = { model = \"a\", family = \"family-a\" }\n\
                    build = { model = \"a\", family = \"family-a\" }\n\
                    review = { model = \"b\", family = \"family-b\", display = \"Model B\" }\n\
                    behaviour = { model = \"b\", family = \"family-b\" }\n\
                    questions = { model = \"a\", family = \"family-a\" }\n\
                    fix = { model = \"a\", family = \"family-a\" }\n\
                    verify = { model = \"b\", family = \"family-b\" }\n";

    #[test]
    fn a_job_reads_its_display_from_its_own_step_only() {
        let config = Config::parse(&with_models(DISPLAY_BODY), Path::new("/")).unwrap();
        let models = &config.models;
        // Review names it; behaviour and verify list the same model without.
        assert_eq!(
            models.display(JobKind::Review, Tier::Normal, "b"),
            Some("Model B")
        );
        assert_eq!(models.display(JobKind::Behaviour, Tier::Normal, "b"), None);
        assert_eq!(models.display(JobKind::Verify, Tier::Normal, "b"), None);
        assert_eq!(models.display(JobKind::Review, Tier::Normal, "c"), None);
    }

    #[test]
    fn a_job_reads_its_display_from_the_tier_it_ran_under() {
        let body = DISPLAY_BODY.replace(
            "review = { model = \"b\", family = \"family-b\", display = \"Model B\" }",
            "review = { small = { model = \"b\", family = \"family-b\" },\n\
             normal = { model = \"b\", family = \"family-b\" },\n\
             deep = { model = \"b\", family = \"family-b\", display = \"Deep B\" } }",
        );
        let config = Config::parse(&with_models(&body), Path::new("/")).unwrap();
        let models = &config.models;
        assert_eq!(
            models.display(JobKind::Review, Tier::Deep, "b"),
            Some("Deep B")
        );
        // The deep entry's display does not mask the normal entry's none.
        assert_eq!(models.display(JobKind::Review, Tier::Normal, "b"), None);
        assert_eq!(models.display(JobKind::Review, Tier::Small, "b"), None);
    }

    #[test]
    fn a_display_matches_the_recorded_identity_with_its_effort() {
        let body = DISPLAY_BODY.replace(
            "review = { model = \"b\", family",
            "review = { model = \"b\", effort = \"high\", family",
        );
        let config = Config::parse(&with_models(&body), Path::new("/")).unwrap();
        assert_eq!(
            config
                .models
                .display(JobKind::Review, Tier::Normal, "b:high"),
            Some("Model B")
        );
        assert_eq!(
            config.models.display(JobKind::Review, Tier::Normal, "b"),
            None
        );
    }
}
