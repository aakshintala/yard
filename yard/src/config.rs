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

pub(crate) mod authority;
pub(crate) mod auto_mode;
mod console;
pub(crate) mod diff;
pub(crate) mod glob;
mod host_checks;
mod host_names;
mod hosts;
pub(crate) mod limits;
pub(crate) mod live;
mod load;
mod mac_home;
pub(crate) mod park_clean;
pub(crate) mod rentals;
mod repo;
mod repos_d;
mod role;
pub(crate) mod role_tools;
pub(crate) mod route_check;
pub(crate) mod routes;
mod sections;
pub mod store_inputs;
pub(crate) mod sweep;

pub use console::*;
pub use glob::Glob;
pub use host_checks::HostCheck;
pub(crate) use host_names::{publish as publish_host_names, shown_condition, shown_host};
pub use hosts::*;
pub use limits::{DEFAULT_STUCK_MINUTES, Limits};
pub use live::Live;
pub(crate) use load::*;
pub use repo::*;
pub(crate) use role::*;
pub use routes::{Alerts, Questions, RepoOf, RoleList};
pub(crate) use sections::*;
pub(crate) use sweep::Sweep;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedCharter {
    pub members: Vec<String>,
    pub charter: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Whether a role may be placed on another machine. No key sets it.
    #[serde(skip)]
    pub(crate) remote_roles: crate::store::RemoteRoles,
    /// Optional global work-in-progress limit; reporting only until admission is built.
    #[serde(default)]
    pub(crate) started_limit: Option<u32>,
    /// The store's database file.
    pub database: PathBuf,
    /// How long a conductor's claim lasts without renewal. It is renewed at
    /// every step, so it must outlast the longest job.
    #[serde(default = "default_lease_secs")]
    pub(crate) lease_secs: u64,
    /// The claim's lease in place of `lease_secs`, which counts whole
    /// seconds. Not a key of the file: `None` but in tests, which shorten
    /// the lease to milliseconds.
    #[serde(skip)]
    pub(crate) lease_override: Option<Duration>,
    /// How long a repo's merge lock lasts without renewal (contracts.md,
    /// the merge step; t-473). Its holder renews it at a third of this, so
    /// a dead holder frees the repo within one lease. From 60 to 600: a merge
    /// request, bounded at 30 seconds, must end inside the lease left when
    /// the keeper first fails (`MIN_MERGE_LOCK_LEASE_SECS`).
    #[serde(default = "default_merge_lock_lease_secs")]
    pub(crate) merge_lock_lease_secs: u64,
    /// The merge lock's lease in place of `merge_lock_lease_secs`. Not a
    /// key of the file: `None` but in tests, which shorten it to
    /// milliseconds.
    #[serde(skip)]
    pub merge_lock_lease_override: Option<Duration>,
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
    /// Rental accounts and optional check-machine configuration.
    #[serde(default)]
    pub(crate) rentals: BTreeMap<String, rentals::Rental>,
    #[serde(default)]
    pub(crate) check_machines: rentals::CheckMachines,
    /// Private network used by rented lane hosts.
    #[serde(default)]
    pub(crate) network: Option<rentals::Network>,
    /// The hosts lanes run on, by name.
    pub(crate) hosts: BTreeMap<String, Host>,
    /// The `[hosts.<name>]` names in the order the file gives them: ties in
    /// placement go to the earlier.
    #[serde(skip)]
    pub(crate) host_order: Vec<String>,
    /// `[github]`: absent until GitHub is connected, which it may be only
    /// while `[repos]` is empty (`docs/design/setup.md`, section 8).
    pub(crate) github: Option<GitHub>,
    pub jobs: Jobs,
    pub models: Models,
    /// The programs model jobs run in, by harness name
    /// (`docs/design/harness.md`, section 1). Every model of every list is
    /// served by exactly one.
    #[serde(default)]
    pub(crate) harness: BTreeMap<String, Harness>,
    pub service: Service,
    #[serde(default)]
    pub(crate) identity: Identity,
    #[serde(default)]
    pub(crate) client: Client,
    /// Optional: the console over HTTP. Absent, `yardd` opens no TCP port.
    #[serde(default)]
    pub(crate) console: Option<Console>,
    /// Optional: the tools' repo, whose versions each worker installs and
    /// each job is pinned to (`docs/design/worker.md`, section 9). Absent,
    /// jobs start unpinned.
    #[serde(default)]
    pub(crate) tools: Option<Tools>,
    /// Optional: the one collection of skills roles search and load
    /// (`docs/design/skills.md`). Absent, `yard skill` says none is set up.
    #[serde(default)]
    pub(crate) skills: Option<Skills>,
    /// How long a wait lasts before the owner hears of it.
    #[serde(default)]
    pub waits: Waits,
    /// `[owner]`: how long an owner answer recorded in session holds
    /// (`docs/design/identities.md`, section 4a). Kept settings: read from
    /// this file only.
    #[serde(default)]
    pub(crate) owner: OwnerSettings,
    /// How long the store keeps what it records.
    #[serde(default)]
    pub(crate) store: StoreSettings,
    /// `[limits]`: what parks a ticket, and the spend brake's multiple.
    #[serde(default)]
    pub(crate) limits: Limits,
    /// What a job's output shows of a provider's limit, and how long a
    /// provider that refused a job stays out (`docs/design/models.md`,
    /// section 2).
    #[serde(default)]
    pub quota: Quota,
    /// When a park nobody acts on reaches the owner.
    #[serde(default)]
    pub(crate) parks: Parks,
    /// `[status]`: how often each repo's role writes its status note
    /// (`docs/design/roles.md`, section 3, "The status note").
    #[serde(default)]
    pub(crate) status: StatusNotes,
    /// What the session log removes, cuts and keeps
    /// (`docs/design/harness.md`, section 3).
    #[serde(default)]
    pub(crate) session_log: SessionLog,
    /// Which role gets each alert a role acts on, and when the owner gets
    /// it instead (console-api.md Amendment 15).
    #[serde(default)]
    pub(crate) alerts: Alerts,
    /// The role each question kind parks for (pipeline.md section 2).
    #[serde(default)]
    pub(crate) questions: Questions,
    /// Required, but read as absent here so the error names the key: an
    /// empty `unknown_filer` fails the load below.
    #[serde(default)]
    pub(crate) tickets: Tickets,
    /// Per-role settings, by role name. The roles are its keys, and no
    /// other name is one.
    #[serde(default)]
    pub(crate) roles: Option<BTreeMap<String, Role>>,
    /// Groups of roles whose activation system prompt shares a charter.
    #[serde(default)]
    pub(crate) shared_charters: BTreeMap<String, SharedCharter>,
    /// The names of `[roles]` in the order the file gives them: the order
    /// a park looks for a grant holder in (`docs/design/parks.md`, section 2).
    #[serde(skip)]
    pub(crate) role_order: Vec<String>,
    /// `[roles] standup_chair` and `standup_wait_minutes`: the two keys of
    /// `[roles]` that are not a role's table (`docs/design/roles.md`,
    /// section 4, "The stand-up").
    #[serde(skip)]
    pub(crate) standup: Standup,
    /// `[roles] sweep_minutes` and `sweep_max_members` (roles.md, section 3).
    #[serde(skip)]
    pub(crate) sweep: Sweep,
    /// `[roles] authority` and `authority_max_bytes` (roles.md, section 1).
    #[serde(skip)]
    pub(crate) authority: authority::Authority,
    /// `[pipeline.<name>]` and `[forms.<name>]`: read from the text by
    /// `conductor::pipeline_load` into `pipelines`, so taken here as is.
    #[serde(default, rename = "pipeline", deserialize_with = "taken")]
    pub(crate) pipeline_tables: (),
    #[serde(default, rename = "forms", deserialize_with = "taken")]
    pub(crate) forms_tables: (),
    /// The pipelines and forms config gives, checked by every load rule of
    /// `docs/design/pipeline.md`, section 1.
    #[serde(skip)]
    pub pipelines: crate::conductor::pipeline_load::Loaded,
    /// The absolute path this config was loaded from; none when parsed from
    /// text. A lane's credential helper is given it, so it finds this
    /// config from a check's clean environment.
    #[serde(skip)]
    pub(crate) source: Option<PathBuf>,
    /// The ticket and PR templates (descriptions.md, section 7), read by
    /// [`Config::load`]; the shipped ones when parsed from text.
    #[serde(skip)]
    pub templates: crate::templates::Templates,
    /// The file's text and the directory its relative paths are read
    /// against, as parsed: what a set value is applied to and checked with
    /// (`docs/design/settings.md`).
    /// One pointer, so a config held by value stays its old size.
    #[serde(skip)]
    pub(crate) file: std::sync::Arc<(String, PathBuf)>,
    /// The roles whose table is a file in [`ROLES_DIR`] beside the config
    /// file, each with that file (`docs/design/roles.md`, Amendment
    /// 2026-12-09). Empty when parsed from text.
    #[serde(skip)]
    pub(crate) role_files: BTreeMap<String, PathBuf>,
}

/// The directory beside the config file that holds one file per role's
/// table, `<name>.toml`, and its charter, `<name>.md`
/// (`docs/design/roles.md`, Amendment 2026-12-09).
pub(crate) const ROLES_DIR: &str = "roles.d";

/// The `.toml` files of `dir`, by role name in name order: none when `dir`
/// does not exist. Subdirectories (`removed/`) are not read, nor are
/// dotfiles such as the `._name.toml` AppleDouble files macOS tar adds
/// (t-1256).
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
            && !name.starts_with('.')
        {
            files.insert(name.to_string(), path.clone());
        }
    }
    Ok(files)
}

/// `value` as TOML writes it inline: a table as `{ k = v }`, so a nested
/// table stays on its key's line.
pub(crate) fn inline(value: &toml::Value) -> String {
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
        if authority::is_key(name) {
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

#[cfg(test)]
pub(crate) mod testing {
    pub(crate) use super::authority::files::{MAY_DECIDE, authority, authority_file, rules_file};
    /// The roles of `yard.example.toml`.
    pub(crate) const ROLES: [&str; 3] = ["surveyor", "flywheel", "switchyard"];
    /// Its `[roles]` and the roles' tables, as it writes them.
    const HEAD: &str = "[roles]\nstandup_chair = \"surveyor\"\n";
    const SWEEP: &str = "sweep_minutes = 15\n";
    const TABLES: [&str; 3] = [
        "[roles.surveyor]\nactivations = false\nratifier = \"flywheel\"\n",
        "[roles.flywheel]\nactivations = false\nratifier = \"surveyor\"\n",
        "[roles.switchyard]\nactivations = false\nratifier = \"surveyor\"\n\
         may = [\"workflows\"]\n",
    ];

    /// The example config, `yard.example.toml`, with `database` as its
    /// database: what a test that needs no other roles loads. It leaves out
    /// the shared role sweep, which a test of it turns on itself.
    pub(crate) fn full(database: &str) -> String {
        // A single-host config: the example is the box's, with a worker.
        let example = include_str!("../yard.example.toml")
            .replace("worker_token = \"keys/lane-host.token\"\n", "")
            .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
            // No test reads a real tool's version unless it asks to.
            .replacen("\n[jobs]\n", "\n[jobs]\nactivation_check = []\n", 1);
        assert!(example.contains(SWEEP), "yard.example.toml has no {SWEEP}");
        let example = example.replacen(SWEEP, "", 1);
        example.replacen(
            "database = \"yard.db\"",
            &format!("database = \"{database}\""),
            1,
        )
    }

    /// [`full`], its repo on the pipeline `grouped`, whose check and two
    /// reviews are one group.
    pub(crate) fn grouped(database: &str) -> String {
        let header = "[repos.\"example/widgets\"]\n";
        let text = full(database);
        assert!(text.contains(header), "the sample repo table moved");
        text.replacen(header, &format!("{header}pipeline = \"grouped\"\n"), 1) + GROUPED
    }

    const GROUPED: &str = r#"
[pipeline.grouped]
rounds_node = "fix"

[pipeline.grouped.questions]
type = "job"
brief = "questions"
done = "build"

[pipeline.grouped.build]
type = "job"
brief = "build"
done = "verdicts"

[pipeline.grouped.verdicts]
type = "group"
members = ["check", "code_review", "behaviour_review"]
pass = "publish"
fail = "fix"

[pipeline.grouped.check]
type = "check"

[pipeline.grouped.code_review]
type = "review"
kind = "code"

[pipeline.grouped.behaviour_review]
type = "review"
kind = "behaviour"

[pipeline.grouped.fix]
type = "job"
brief = "fix"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "verdicts"

[pipeline.grouped.publish]
type = "publish"
done = "wait_ci"

[pipeline.grouped.wait_ci]
type = "wait_ci"
pass = "merge"

[pipeline.grouped.merge]
type = "merge"
"#;

    /// `text` as a new install has it: no repo and no `[github]`.
    pub(crate) fn unconnected(text: &str) -> String {
        let mut kept = String::new();
        let mut drop = false;
        for line in text.lines() {
            if line.starts_with('[') {
                let name = line.trim_start_matches('[');
                drop = name.starts_with("repos.") || name.starts_with("github");
            }
            if !drop {
                kept.push_str(line);
                kept.push('\n');
            }
        }
        kept.push_str("[repos]\n");
        kept
    }

    /// [`full`] with no role, for a test that names all of its own. It loads
    /// only with a table for each role its text names.
    pub(crate) fn text(database: &str) -> String {
        let mut text = full(database);
        for part in [HEAD].into_iter().chain(TABLES) {
            assert!(text.contains(part), "yard.example.toml has no {part}");
            text = text.replacen(part, "", 1);
        }
        text
    }

    /// [`text`] with each role it names as `role`, for a test whose roles
    /// are exactly the ones it writes.
    pub(crate) fn only(database: &str, role: &str) -> String {
        let mut text = text(database);
        for (key, old) in [("role", "flywheel"), ("unknown_filer", "surveyor")] {
            let line = format!("\n{key} = \"{old}\"\n");
            assert!(text.contains(&line), "yard.example.toml has no {line}");
            text = text.replacen(&line, &format!("\n{key} = \"{role}\"\n"), 1);
        }
        text
    }

    /// `text`, which is [`full`] and what a test adds, less the example's
    /// `[roles]` when the test writes its own, and less the example's table
    /// of each role the test writes one for. A `[roles]` of the test's that
    /// names no stand-up chair keeps the example's, and so does a role's
    /// table that names no ratifier.
    pub(crate) fn own_roles(text: &str) -> String {
        let mut text = text.to_string();
        for part in [HEAD].into_iter().chain(TABLES) {
            let header = part.split_inclusive('\n').next().unwrap_or(part);
            let own = format!("\n{header}");
            if text.matches(&own).count() > 1 {
                text = text.replacen(part, "", 1);
                let ratifier = part.lines().find(|line| line.starts_with("ratifier = "));
                let table = text.split_once(&own).map_or("", |(_, after)| after);
                let table = table.split("\n[").next().unwrap_or("");
                if let Some(line) = ratifier.filter(|_| !table.contains("ratifier = ")) {
                    text = text.replacen(&own, &format!("{own}{line}\n"), 1);
                }
            }
        }
        if !text.contains("\nstandup_chair = ") {
            text = text.replacen("\n[roles]\n", &format!("\n{HEAD}"), 1);
        }
        text
    }

    /// `text`, a whole config, with each `[alerts]` key it leaves out that has
    /// no repo's role as its default naming who acts on it in the example's
    /// team, for a test of what that role then has.
    pub(crate) fn team_alerts(text: &str) -> String {
        const KEYS: [&str; 9] = [
            "host = \"switchyard\"",
            "github_repo = \"switchyard\"",
            "ci_queued = \"switchyard\"",
            "activation_failed = \"switchyard\"",
            "ci = \"switchyard\"",
            "token_cap = \"flywheel\"",
            "quota = \"flywheel\"",
            "idle = \"flywheel\"",
            "github = [\"switchyard\", \"flywheel\"]",
        ];
        const TABLE: &str = "\n[alerts]\n";
        let mut text = text.to_string();
        if !text.contains(TABLE) {
            text += TABLE;
        }
        let (before, table) = text.split_once(TABLE).unwrap();
        let set = table.split("\n[").next().unwrap_or("");
        let unset: String = KEYS
            .iter()
            .filter(|line| {
                let key = line.split_inclusive("= ").next().unwrap_or(line);
                !set.lines().any(|line| line.starts_with(key))
            })
            .map(|line| format!("{line}\n"))
            .collect();
        format!("{before}{TABLE}{unset}{table}")
    }

    /// `Config::parse` of [`own_roles`].
    pub(crate) fn parse(
        text: &str,
        dir: &std::path::Path,
    ) -> Result<super::Config, toml::de::Error> {
        super::Config::parse(&own_roles(text), dir)
    }
}

#[cfg(test)]
mod alerts_tests;
#[cfg(test)]
mod cpu_tests;
#[cfg(test)]
mod reserve_tests;

#[cfg(test)]
mod tests;
