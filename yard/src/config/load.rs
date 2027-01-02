//! Loading the config: its errors, `[roles]`'s standup keys, and the checks
//! and accessors on [`Config`].

use crate::conductor::pipeline_load::LoadedConfig;

use super::*;

/// Why a config with no `PATH` for its jobs does not load: `key` names
/// the key (`[jobs] path` in yard.toml, `path` in a worker's file), and the
/// message gives this process's own `PATH` as a line to copy in, since
/// nothing falls back to it.
pub(crate) fn no_jobs_path(key: &str) -> String {
    let here = std::env::var_os("PATH").unwrap_or_default();
    let line = path_line(&here.to_string_lossy());
    format!(
        "{key} is not set: it is the PATH every job and check runs with, and nothing \
         falls back to this process's own. This process's PATH, to copy in: {line}"
    )
}

/// `path = <path>` as a TOML line, quoted as the file needs it.
pub(crate) fn path_line(path: &str) -> String {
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
    #[error("config {path}: {message}")]
    Repos { path: PathBuf, message: String },
}

/// Names that are not roles: the owner, yardd's own uid and every
/// addressee. A role name also lands in URL paths and identity names, so
/// it is held to a plain charset.
const RESERVED_NAMES: [&str; 4] = [crate::store::OWNER, "admin", "all", "yardd"];

/// Why a job `yardd` starts as its own child has no network API to reach.
pub(crate) const NO_JOB_API_URL: &str = "no address for yardd's network API, which a job yardd starts \
     on its own host reaches it at as its lane: set [client] url or [console] listen";

/// The keys of `[roles]` that are settings, not a role's table.
pub(crate) const STANDUP_KEYS: [&str; 2] = ["standup_chair", "standup_wait_minutes"];

pub use crate::values::routing::Standup;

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
    // An empty list is a set role model of none (settings.md): the key goes.
    match value.as_array().is_some_and(Vec::is_empty) {
        true => at.remove(last),
        false => at.insert(last.clone(), value),
    };
    Ok(())
}

pub(crate) use crate::values::authority::BARE_TOKEN_ROLES;

impl Config {
    /// Render the common and member portions of a shared charter, if configured.
    pub(crate) fn shared_charter_parts(
        &self,
        name: &str,
        charter: &str,
    ) -> Result<Option<(String, String)>, String> {
        let Some(group) = self
            .shared_charters
            .values()
            .find(|group| group.members.iter().any(|member| member == name))
        else {
            return Ok(None);
        };
        let shared = std::fs::read_to_string(&group.charter)
            .map_err(|error| format!("{}: {error}", group.charter.display()))?;
        let repo = self
            .repos
            .iter()
            .filter(|(_, repo)| repo.role.as_deref() == Some(name))
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let common = crate::brief::whole("Shared charter", &shared, usize::MAX).text;
        let member = format!("Role: {name}; repo: {repo}\n\n{}\n\n", charter.trim_end());
        Ok(Some((common, member)))
    }

    /// Combine shared and member rules in the single-frame session layouts.
    pub(crate) fn single_frame_charter(&self, name: &str, charter: &str) -> Result<String, String> {
        match self.shared_charter_parts(name, charter)? {
            Some((common, member)) => {
                if common.len() + member.len() > self.role(name).charter_max_bytes {
                    return Err("shared charter and role part exceed charter_max_bytes".to_string());
                }
                Ok(format!(
                    "{}\n\n{}",
                    common
                        .strip_prefix("## Shared charter\n\n")
                        .unwrap_or(&common)
                        .trim_end(),
                    member.trim_end()
                ))
            }
            None => Ok(charter.to_string()),
        }
    }

    /// The hosts in the order the config file lists them.
    pub(crate) fn host_order(&self) -> Vec<&String> {
        let mut hosts: Vec<&String> = self.hosts.keys().collect();
        hosts.sort_by_key(|host| self.host_order.iter().position(|h| h == *host));
        hosts
    }

    /// Whether `host`'s jobs and git run in its worker: it has a
    /// `worker_token`.
    pub fn remote(&self, host: &str) -> bool {
        self.hosts
            .get(host)
            .is_some_and(|host| host.worker_token.is_some() || host.rented.is_some())
    }

    /// Whether `yardd` starts some job as its own child: the service host,
    /// or another host, has no `worker_token`.
    pub(crate) fn runs_in_process(&self) -> bool {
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

    /// Refuse activated roles running as yardd's actual uid, only in yardd.
    pub fn check_daemon_role_uid(&self, daemon_uid: u32) -> Result<(), String> {
        if self.identity.enforce == Enforce::On {
            for (name, role) in self
                .roles
                .iter()
                .flatten()
                .filter(|(_, role)| role.activations)
            {
                if let Some(account) = &role.account
                    && crate::accounts::user(account).is_some_and(|(uid, _)| uid == daemon_uid)
                {
                    return Err(format!(
                        "[roles.{name}] account {account:?} is yardd's user: set account to a distinct role user, or turn enforce down"
                    ));
                }
            }
        }
        Ok(())
    }

    /// Why review trust (identities.md ticket 6) cannot hold under this
    /// config, or `None` when it can: `enforce` is not `on`, or `yardd`
    /// runs some host's jobs as its own children, which makes them admin.
    /// `yard review trust-on` is refused for it, and once trust is on
    /// `yardd` will not start with it.
    pub(crate) fn review_trust_refusal(&self) -> Option<String> {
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
    /// and no other name. The names `yard status --role` takes and the
    /// console lists; the order is the "config order" of
    /// `docs/design/parks.md` section 2.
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
            skills: self.skills.is_some().then(|| crate::store::SkillPacks {
                dir: self.jobs.state.join("skills"),
                read: crate::skills::read_post_skill,
            }),
            outside_posts: self.github.as_ref().is_some_and(|g| g.outside.is_some()),
            role_host: self.service.host.clone(),
            remote_hosts: roles
                .iter()
                .flat_map(|name| {
                    self.hosts
                        .keys()
                        .filter(|host| **host != self.service.host)
                        .map(move |host| {
                            let why = self.remote_role_refusal(name, host);
                            ((name.clone(), host.clone()), why.map_or(Ok(()), Err))
                        })
                })
                .collect(),
            role_hosts: roles
                .iter()
                .map(|name| {
                    (
                        name.clone(),
                        self.role(name)
                            .first_host()
                            .unwrap_or(&self.service.host)
                            .to_string(),
                    )
                })
                .collect(),
            role_lists: roles
                .iter()
                .filter_map(|name| Some((name.clone(), self.role(name).hosts?)))
                .collect(),
            set_up: self
                .roles
                .iter()
                .flatten()
                .map(|(name, _)| name.clone())
                .collect(),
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
                .keys()
                .map(|name| (name.clone(), self.repo_triage(name).to_string()))
                .collect(),
            repo_roles: self
                .repos
                .keys()
                .filter_map(|name| Some((name.clone(), self.repo_role(name)?.to_string())))
                .collect(),
            roles,
            parks,
            workflows,
            unknown_filer: self.tickets.unknown_filer.clone(),
            yardd_replies_to: self
                .console
                .as_ref()
                .and_then(|console| console.yardd_replies_to.clone()),
            app_reports: self
                .console
                .as_ref()
                .and_then(|console| console.app_reports.clone()),
            alerts: self.alerts.clone(),
            questions: self.questions.clone(),
            ratifiers: self.ratifiers(),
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
            sweep: self.sweep,
        }
    }

    /// The roles `yardd` starts activations for: a `[roles.<name>]` table
    /// with `activations` on, a charter and a model. A table without a
    /// charter or model cannot build a brief or start a job, so it stays a
    /// long session.
    pub(crate) fn activating_roles(&self) -> Vec<(&str, &Role)> {
        self.roles
            .iter()
            .flatten()
            .filter(|(_, role)| role.activations && role.charter.is_some() && role.model.is_some())
            .map(|(name, role)| (name.as_str(), role))
            .collect()
    }

    /// The roles yard runs as jobs, as the console says it (D-1376-1): a
    /// `[roles.<name>]` table with `activations` on.
    pub(crate) fn job_roles(&self) -> Vec<&str> {
        let tables = self.roles.iter().flatten();
        tables
            .filter(|(_, role)| role.activations)
            .map(|(name, _)| name.as_str())
            .collect()
    }

    /// The roles with a `[roles.<name>]` table, `activations` on and no
    /// `max_tokens_per_day`: a role's tag of one is refused, and a role's
    /// post to one starts no activation.
    pub(crate) fn unbudgeted_roles(&self) -> Vec<String> {
        let tables = self.roles.iter().flatten();
        tables
            .filter(|(_, role)| role.activations && role.max_tokens_per_day.is_none())
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// What a load warns about without failing: each activating role with
    /// no `max_tokens_per_day`.
    pub(crate) fn warnings(&self) -> Vec<String> {
        let mut warnings: Vec<String> = self
            .unbudgeted_roles()
            .into_iter()
            .map(|name| {
                format!(
                    "role {name} has activations on and no max_tokens_per_day: \
                     a role's tag of it is refused and a role's post to it starts \
                     nothing until [roles.{name}] sets one"
                )
            })
            .collect();
        warnings.extend(self.authority.fixed_part_warnings(self));
        warnings
    }

    /// What a load from a file warns about in `generated`: each glob that
    /// matches no file in the tree of the repo's base branch as fetched into
    /// its clone under `clones` (repos.md section 2). A repo with no clone on this host, or whose
    /// clone git cannot list, is not checked.
    pub(crate) fn generated_warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        for (name, repo) in &self.repos {
            if repo.generated.is_empty() {
                continue;
            }
            let Some(tracked) = tracked_files(&self.clones.join(name), &repo.base_branch) else {
                continue;
            };
            for entry in &repo.generated {
                if !tracked.iter().any(|path| entry.paths.matches(path)) {
                    warnings.push(format!(
                        "[repos.{name:?}] generated {:?} matches no file tracked in the repo",
                        entry.paths.as_str()
                    ));
                }
            }
        }
        warnings
    }

    /// What a load from a file warns about until each role's table is
    /// moved: one line per `[roles.<name>]` table in the config file, naming
    /// the role and the file it moves to (`docs/design/roles.md`, Amendment
    /// 2026-12-09). None for a config parsed from text.
    pub(crate) fn move_warnings(&self) -> Vec<String> {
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
            .filter(|host| host.worker_token.is_none() && host.rented.is_none())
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
    pub(crate) fn file_script_hosts(&self) -> Vec<String> {
        self.console
            .as_ref()
            .map_or_else(file_script_hosts, |console| {
                console.file_script_hosts.clone()
            })
    }

    /// `[console] triage`. Unset, or with no console, the role `[tickets]
    /// unknown_filer` names, not the chief: triage is done in an activation
    /// and the chief has none (console-api.md, Triage).
    pub(crate) fn triage(&self) -> &str {
        self.console
            .as_ref()
            .and_then(|console| console.triage.as_deref())
            .unwrap_or(&self.tickets.unknown_filer)
    }

    /// The role that triages `repo`: its `[repos.<repo>.import] triage`
    /// when set, else the repo's `role` (D-741-1, D-1064-1); `[console]
    /// triage` for a repo the config does not name. Every reader of a
    /// repo's triage role goes through here: the milestone ask (order.md
    /// section 7) and the import's and the poll's parks and topics, through
    /// `ParkRouting::repo_triage` in the store, which holds this for each
    /// repo.
    pub(crate) fn repo_triage(&self, repo: &str) -> &str {
        self.repos
            .get(repo)
            .and_then(|settings| settings.import.triage.as_deref())
            .or_else(|| self.repo_role(repo))
            .unwrap_or_else(|| self.triage())
    }

    /// The role that takes a park file's park on an issue of `repo` when the
    /// file names none: `[repos.<repo>.import] scheduler`, else the repo's
    /// role (move.md section 3).
    pub(crate) fn repo_scheduler(&self, repo: &str) -> &str {
        self.repos
            .get(repo)
            .and_then(|settings| settings.import.scheduler.as_deref())
            .or_else(|| self.repo_role(repo))
            .unwrap_or_else(|| self.triage())
    }

    /// `[repos.<repo>] role`: the role that owns `repo` and takes its parks
    /// when no fixed route or `parks` list does (parks.md section 2). None
    /// for a repo the config does not name.
    pub(crate) fn repo_role(&self, repo: &str) -> Option<&str> {
        self.repos.get(repo)?.role.as_deref()
    }

    /// `[console] silent_minutes`, or its default with no console.
    pub(crate) fn silent_minutes(&self) -> u32 {
        self.console
            .as_ref()
            .map_or(DEFAULT_SILENT_MINUTES, |console| console.silent_minutes)
    }

    /// `[console] stuck_minutes`, or its default with no console.
    pub(crate) fn stuck_minutes(&self) -> u32 {
        self.console
            .as_ref()
            .map_or(DEFAULT_STUCK_MINUTES, |console| console.stuck_minutes)
    }

    /// `[console] pages`: on by default and with no console.
    pub(crate) fn pages_on(&self) -> bool {
        self.console.as_ref().is_none_or(|console| console.pages)
    }

    /// `[console] start_command`, or none.
    pub(crate) fn start_command(&self) -> Option<&str> {
        self.console
            .as_ref()
            .and_then(|console| console.start_command.as_deref())
    }

    /// The settings of role `name`: its table, or the defaults.
    pub(crate) fn role(&self, name: &str) -> Role {
        let table = self.roles.as_ref().and_then(|roles| roles.get(name));
        table.cloned().unwrap_or_default()
    }

    /// Whether a role may request the standard GitHub token for this repo.
    pub(crate) fn role_gh_repo(&self, role: &str, repo: &str) -> bool {
        self.repos.get(repo).is_some_and(|settings| {
            self.role(role).chief
                || settings.role.as_deref() == Some(role)
                || settings.import.triage.as_deref() == Some(role)
                || settings
                    .second_review
                    .as_ref()
                    .is_some_and(|second| second.role == role)
        })
    }

    /// The grants of role `name`: its `may`, less its `may_not`. None for a
    /// name with no `[roles.<name>]` table: no role.
    pub(crate) fn grants(&self, name: &str) -> Option<BTreeSet<Grant>> {
        let role = self.roles.as_ref()?.get(name)?;
        let mut grants: BTreeSet<Grant> = role.may.iter().copied().collect();
        for grant in &role.may_not {
            grants.remove(grant);
        }
        Some(grants)
    }

    /// Yard's own repo: `[service] own_repo`, else the one repo served.
    /// `None` when several are served and the key names none.
    pub(crate) fn own_repo(&self) -> Option<&str> {
        if let Some(own) = &self.service.own_repo {
            return Some(own);
        }
        let mut served = self.repos.keys();
        match (served.next(), served.next()) {
            (Some(only), None) => Some(only),
            _ => None,
        }
    }

    /// Read and check the config file.
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        Ok(Config::load_with_file(path)?.0)
    }

    /// [`Config::load`], with the file's keys as it read them: a reload
    /// names the keys that changed from them (`docs/design/settings.md`).
    pub(crate) fn load_with_file(path: &Path) -> Result<(Config, toml::Table), ConfigError> {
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
        let text = repos_d::join(&text, path, &base.join("repos.d"))?;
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
        let generated = config.generated_warnings();
        for warning in config
            .warnings()
            .into_iter()
            .chain(config.move_warnings())
            .chain(generated)
        {
            eprintln!("yard: config {}: {warning}", path.display());
        }
        // It parsed as a config, so it parses as a table.
        let file = text.parse::<toml::Table>().unwrap_or_default();
        Ok((config, file))
    }

    /// The pipelines of `repo`'s tickets: its `pipeline` over what config
    /// loaded. A repo config does not name runs the defaults.
    pub(crate) fn repo_pipelines(
        &self,
        repo: &str,
    ) -> crate::conductor::pipeline_load::RepoPipelines {
        crate::conductor::pipeline_load::RepoPipelines {
            loaded: self.pipelines.clone(),
            setting: self.repos.get(repo).and_then(|repo| repo.pipeline.clone()),
        }
    }

    /// The shape of `ticket` on its repo's pipeline for its kind.
    pub(crate) fn shape(&self, ticket: &crate::store::Ticket) -> crate::conductor::Shape {
        crate::conductor::Shape::from(ticket)
            .on(self.repo_pipelines(&ticket.repo).for_kind(ticket.kind))
            .under(self.limits)
    }

    /// Each repo's `milestones`, for the one read that seeds the store's
    /// `milestones` table (`Store::seed_milestones`).
    pub(crate) fn milestones(&self) -> crate::store::Milestones {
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
    pub(crate) fn parse_with(
        text: &str,
        base: &Path,
        sets: &[(Vec<String>, toml::Value)],
    ) -> Result<Config, toml::de::Error> {
        let mut table: toml::Table = toml::from_str(text)?;
        for (path, value) in sets {
            put(&mut table, path, value.clone()).map_err(serde::de::Error::custom)?;
        }
        // Keys removed with the permission prompt, refused by name rather
        // than as unknown (t-1183).
        if let Some(owner) = table.get("owner").and_then(toml::Value::as_table)
            && let Some(key) = super::REMOVED_OWNER_KEYS
                .into_iter()
                .find(|key| owner.contains_key(*key))
        {
            return Err(serde::de::Error::custom(super::removed_owner_key(key)));
        }
        // `[roles]` holds settings beside the roles' tables: read them out
        // first, so the rest deserializes as the role tables it is.
        let (authority, authority_given) = authority::take(&mut table)?;
        let (sweep, sweep_given) = sweep::take(&mut table)?;
        let as_written = sets.is_empty() && !authority_given && !sweep_given;
        let (mut config, standup, chair_given) = deserialize(text, table, as_written)?;
        config.file = std::sync::Arc::new((text.to_string(), base.to_path_buf()));
        config.standup = standup;
        config.sweep = sweep;
        config.authority = authority;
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
        if config.skills.is_none() {
            let named = config
                .pipelines
                .pipelines
                .values()
                .find_map(|pipeline| {
                    let node = pipeline.nodes.iter().find(|node| node.skills.is_some())?;
                    Some(format!("pipeline.{}.{}.skills", pipeline.name, node.name))
                })
                .or_else(|| {
                    config.roles.as_ref()?.iter().find_map(|(name, role)| {
                        role.skills.as_ref().map(|_| format!("roles.{name}.skills"))
                    })
                });
            if let Some(key) = named {
                return Err(serde::de::Error::custom(format!(
                    "{key} is set and there is no [skills] repo to read them from"
                )));
            }
        }
        for (name, repo) in &config.repos {
            if let Some(check) = repo
                .linux_checks
                .iter()
                .find(|check| repo.mac_checks.contains(check))
            {
                return Err(serde::de::Error::custom(format!(
                    "[repos.{name:?}] check {check:?} is in both linux_checks and mac_checks"
                )));
            }
            if repo.no_ci && config.service.own_repo.as_deref() == Some(name.as_str()) {
                return Err(serde::de::Error::custom(format!(
                    "`no_ci` on {name}: yard deploys itself from it, and picks a commit by its finished CI run"
                )));
            }
            repo.check_policy()
                .map_err(|error| serde::de::Error::custom(format!("[repos.{name:?}] {error}")))?;
            repo.check_form()
                .map_err(|error| serde::de::Error::custom(format!("[repos.{name:?}] {error}")))?;
            repo.import.check().map_err(|error| {
                serde::de::Error::custom(format!("[repos.{name:?}.import] {error}"))
            })?;
            if let Some(hold) = &repo.release_hold {
                hold.check().map_err(|error| {
                    serde::de::Error::custom(format!("[repos.{name:?}.release_hold] {error}"))
                })?;
            }
            repo.check_alert_workflows(name)
                .map_err(serde::de::Error::custom)?;
            repo.pull_requests.check().map_err(|error| {
                serde::de::Error::custom(format!("[repos.{name:?}.pull_requests] {error}"))
            })?;
            crate::config::HostCheck::check_all(&repo.host_checks).map_err(|error| {
                serde::de::Error::custom(format!("[repos.{name:?}.host_checks] {error}"))
            })?;
            if repo.skip_check_after_ci_failed && repo.ci_covers_check_on.is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "[repos.{name:?}] skip_check_after_ci_failed needs ci_covers_check_on"
                )));
            }
            repo.check_ci_test_parts()
                .map_err(|error| serde::de::Error::custom(format!("[repos.{name:?}] {error}")))?;
            if repo.ci_verdict.is_some() {
                repo.check_ci_verdict().map_err(|error| {
                    serde::de::Error::custom(format!("[repos.{name:?}] {error}"))
                })?;
            }
            if let Some(second) = &repo.second_review {
                second.check().map_err(|error| {
                    serde::de::Error::custom(format!("[repos.{name:?}.second_review] {error}"))
                })?;
            }
            park_clean::check_park_clean(repo.park_clean.as_deref().unwrap_or_default())
                .map_err(|error| serde::de::Error::custom(format!("[repos.{name:?}] {error}")))?;
            if let Some(patterns) = &repo.failed_test_pattern {
                patterns.compile().map_err(|error| {
                    serde::de::Error::custom(format!("[repos.{name:?}] {error}"))
                })?;
            }
            if let Some(patterns) = &repo.passed_test_pattern {
                patterns
                    .compile_for("passed_test_pattern")
                    .map_err(|error| {
                        serde::de::Error::custom(format!("[repos.{name:?}] {error}"))
                    })?;
            }
            if let Some(patterns) = &repo.fix_first_pattern {
                patterns.compile_for("fix_first_pattern").map_err(|error| {
                    serde::de::Error::custom(format!("[repos.{name:?}] {error}"))
                })?;
            }
            if let Some(patterns) = &repo.local_fix_first_pattern {
                patterns
                    .compile_for("local_fix_first_pattern")
                    .map_err(|error| {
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
            for entry in &repo.generated {
                if entry.regenerate.trim().is_empty() {
                    return Err(serde::de::Error::custom(format!(
                        "[repos.{name:?}] generated {:?} has an empty regenerate command",
                        entry.paths.as_str()
                    )));
                }
            }
        }
        config.role_order = table_order(text, "roles")?;
        config.role_order.retain(|name| !authority::is_key(name));
        // One rule for the chair, at yardd's start and at role add alike
        // (roles.md section 4): named, it must be a configured role; unset,
        // the only role chairs, two or more need it named, none need none.
        let configured: Vec<&str> = config
            .roles
            .iter()
            .flatten()
            .map(|(n, _)| n.as_str())
            .collect();
        if chair_given {
            if !configured.contains(&config.standup.chair.as_str()) {
                return Err(serde::de::Error::custom(format!(
                    "[roles] standup_chair {:?} is not a configured role: name one with a \
                     [roles.<name>] table",
                    config.standup.chair
                )));
            }
        } else {
            match configured.as_slice() {
                [] => config.standup.chair = String::new(),
                [only] => config.standup.chair = only.to_string(),
                many => {
                    return Err(serde::de::Error::custom(format!(
                        "[roles] standup_chair is not set and {} roles are configured: name \
                         the one that chairs the stand-up, one of {}",
                        many.len(),
                        many.join(", ")
                    )));
                }
            }
        }
        // With two moved roles a stand-up runs, and its chair must be one of
        // them or a session, a role with a table and `activations = false`
        // that does step 5 through the CLI (t-1201): else each stand-up
        // would close with no chair's turn, measure or summary, whether the
        // chair was named or left to its default.
        let moved = config.activating_roles();
        let session = config
            .roles
            .iter()
            .flatten()
            .any(|(name, role)| *name == config.standup.chair && !role.activations);
        if moved.len() >= 2
            && !session
            && !moved.iter().any(|(name, _)| *name == config.standup.chair)
        {
            return Err(serde::de::Error::custom(format!(
                "[roles] standup_chair {:?} is not one of the {} roles that start activations, \
                 nor a role with activations = false: name one with standup_chair",
                config.standup.chair,
                moved.len()
            )));
        }
        // The chief is one role, and one that never activates: it runs jobs
        // outside an activation, which an activating role's own would not be.
        let chiefs: Vec<&str> = config
            .roles
            .iter()
            .flatten()
            .filter(|(_, role)| role.chief)
            .map(|(name, _)| name.as_str())
            .collect();
        if chiefs.len() > 1 {
            return Err(serde::de::Error::custom(format!(
                "chief = true is on {} roles ({}): the chief of staff is one role",
                chiefs.len(),
                chiefs.join(", ")
            )));
        }
        if let Some((name, _)) = config
            .roles
            .iter()
            .flatten()
            .find(|(_, role)| role.chief && role.activations)
        {
            return Err(serde::de::Error::custom(format!(
                "[roles.{name}] chief = true needs activations = false: the chief is a session \
                 outside yard"
            )));
        }
        super::rentals::validate(
            &mut config.rentals,
            &mut config.check_machines,
            &config.repos,
            base,
        )
        .map_err(serde::de::Error::custom)?;
        if let Some(skills) = &config.skills {
            skills.validate().map_err(serde::de::Error::custom)?;
        }
        super::rentals::validate_lane_hosts(&mut config, base).map_err(serde::de::Error::custom)?;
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
        if let Some(path) = config
            .console
            .as_mut()
            .and_then(|c| c.apns_key_file.as_mut())
        {
            resolve(path);
        }
        match &mut config.github {
            Some(github) => {
                if let Some(outside) = &github.outside {
                    let name = &outside.key_credential;
                    if name.is_empty()
                        || name == "."
                        || name == ".."
                        || Path::new(name).file_name() != Some(name.as_ref())
                    {
                        return Err(serde::de::Error::custom(
                            "[github.outside] key_credential must be a file name",
                        ));
                    }
                }
                for (table, app) in [
                    ("agents", &mut github.agents),
                    ("reviewer", &mut github.reviewer),
                ] {
                    match (&mut app.key_path, &app.key_credential) {
                        (Some(path), None) => resolve(path),
                        (None, Some(name))
                            if !name.is_empty()
                                && Path::new(name).file_name() == Some(name.as_ref()) => {}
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
            }
            None => {
                if let Some(repo) = config.repos.keys().next() {
                    return Err(serde::de::Error::custom(format!(
                        "[github] is missing and [repos.{repo:?}] needs it: add [github] with \
                         its api, [github.agents] and [github.reviewer]"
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
        config.authority.path.iter_mut().for_each(resolve);
        config
            .authority
            .auto_mode_rules
            .iter_mut()
            .for_each(resolve);
        for (name, role) in config.roles.iter_mut().flatten() {
            if let Some(path) = &mut role.charter {
                resolve(path);
            }
            if let Some(path) = &mut role.runner {
                resolve(path);
            }
            role.authority_max_bytes = config.authority.max_bytes;
            for host in role.machines.keys() {
                if !config.hosts.contains_key(host) {
                    return Err(serde::de::Error::custom(format!(
                        "[roles.{name}.machines.{host}] names no configured host"
                    )));
                }
                if host == &config.service.host {
                    return Err(serde::de::Error::custom(format!(
                        "[roles.{name}.machines.{host}] is [service] host: set the role's own account and runner"
                    )));
                }
            }
            for (key, host) in role
                .host
                .iter()
                .map(|host| ("host", host))
                .chain(role.hosts.iter().flatten().map(|host| ("hosts", host)))
            {
                if !config.hosts.contains_key(host) {
                    return Err(serde::de::Error::custom(format!(
                        "[roles.{name}] {key} {host:?} names no configured host"
                    )));
                }
            }
            let role_part = config
                .shared_charters
                .values()
                .any(|group| group.members.contains(name));
            role.check(name, role_part)
                .map_err(serde::de::Error::custom)?;
        }
        let mut shared_members = BTreeSet::new();
        for (group_name, group) in &mut config.shared_charters {
            resolve(&mut group.charter);
            let text = std::fs::read_to_string(&group.charter).map_err(|error| {
                serde::de::Error::custom(format!("[shared_charters.{group_name}] charter: {error}"))
            })?;
            if text.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "[shared_charters.{group_name}] charter is empty"
                )));
            }
            let mut cache = None;
            for name in &group.members {
                let role = config
                    .roles
                    .as_ref()
                    .and_then(|roles| roles.get(name))
                    .ok_or_else(|| {
                        serde::de::Error::custom(format!(
                            "[shared_charters.{group_name}] unknown role {name}"
                        ))
                    })?;
                if !shared_members.insert(name.clone()) {
                    return Err(serde::de::Error::custom(format!(
                        "role {name} occurs in more than one shared charter"
                    )));
                }
                let value = role.prompt_cache_setting();
                if cache.is_some_and(|previous| previous != value) {
                    return Err(serde::de::Error::custom(format!(
                        "[shared_charters.{group_name}] members have different prompt_cache values"
                    )));
                }
                cache = Some(value);
            }
        }
        for (name, role) in config.roles.iter().flatten() {
            if !config
                .shared_charters
                .values()
                .any(|group| group.members.contains(name))
            {
                continue;
            }
            let charter = match role.charter.as_deref() {
                Some(path) => std::fs::read_to_string(path).map_err(serde::de::Error::custom)?,
                None => String::new(),
            };
            if let Some((common, member)) = config
                .shared_charter_parts(name, &charter)
                .map_err(serde::de::Error::custom)?
                && common.len() + member.len() > role.charter_max_bytes
            {
                return Err(serde::de::Error::custom(format!(
                    "[roles.{name}] shared charter and role part exceed charter_max_bytes {}",
                    role.charter_max_bytes
                )));
            }
        }
        (config.authority.check_roles(&config.roles)).map_err(serde::de::Error::custom)?;
        let activating = config
            .activating_roles()
            .first()
            .map(|(name, _)| name.to_string());
        let on_claude = config
            .activating_roles()
            .iter()
            .find(|(_, role)| {
                super::role_tools::reached(&config, role)
                    .iter()
                    .any(|(harness, _)| *harness == "claude")
            })
            .map(|(name, _)| name.to_string());
        super::auto_mode::check(
            &config.authority,
            activating.as_deref(),
            on_claude.as_deref(),
        )
        .map_err(serde::de::Error::custom)?;
        config
            .models
            .check_families()
            .map_err(serde::de::Error::custom)?;
        let planned = config.pipelines.plan_family_refusals(&config.models);
        if !planned.is_empty() {
            return Err(serde::de::Error::custom(planned.join("\n")));
        }
        if let Some(row) = config.models.pool.iter().find(|entry| entry.equal) {
            return Err(serde::de::Error::custom(format!(
                "[[models.pool]] marks model {:?} equal: a pool row has no entry before it, \
                 so mark it on the list",
                row.model
            )));
        }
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
        if config.started_limit == Some(0) {
            return Err(serde::de::Error::custom("started_limit must be at least 1"));
        }
        if !(MIN_MERGE_LOCK_LEASE_SECS..=600).contains(&config.merge_lock_lease_secs) {
            return Err(serde::de::Error::custom(format!(
                "merge_lock_lease_secs is {}: it is from {MIN_MERGE_LOCK_LEASE_SECS} to 600",
                config.merge_lock_lease_secs
            )));
        }
        let move_secs = config.service.lane_wait_move_secs;
        if move_secs != 0 && !LANE_WAIT_MOVE_SECS.contains(&move_secs) {
            return Err(serde::de::Error::custom(format!(
                "[service] lane_wait_move_secs is {move_secs}: it is 0, which turns the move off, \
                 or {} to {}",
                LANE_WAIT_MOVE_SECS.start(),
                LANE_WAIT_MOVE_SECS.end()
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
        for entry in &config.service.backup_push {
            use crate::service::backup_push::Destination;
            let tilde = match Destination::parse(entry) {
                Destination::Ssh { dir, .. } => dir.starts_with('~'),
                Destination::Local(dir) => dir.to_string_lossy().starts_with('~'),
                Destination::Rclone(_) => false,
            };
            if tilde {
                return Err(serde::de::Error::custom(format!(
                    "[service] backup_push entry {entry:?} starts its path with ~, which is \
                     never expanded: use a relative path (over SSH, from the login's home) \
                     or an absolute one"
                )));
            }
        }
        let service = &config.service;
        if let Some(entry) = service
            .backup_push_hourly
            .iter()
            .find(|entry| !service.backup_push.contains(entry))
        {
            return Err(serde::de::Error::custom(format!(
                "[service] backup_push_hourly entry {entry:?} is not in backup_push"
            )));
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
        for (name, host) in &config.hosts {
            check_reserve(name, host, &config.repos).map_err(serde::de::Error::custom)?;
            if let Some(shown) = &host.display_name
                && (shown.trim().is_empty() || shown.chars().any(char::is_control))
            {
                return Err(serde::de::Error::custom(format!(
                    "[hosts.{name}] display_name is one line of text, not empty"
                )));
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
        // Before the account checks of `enforce = "on"`, so a role on a tool
        // with no reviewer is told everything it is missing.
        super::role_tools::check(&config, &super::role_tools::declared)
            .map_err(serde::de::Error::custom)?;
        for (name, role) in config.roles.iter().flatten() {
            for host in role.host.iter().chain(role.hosts.iter().flatten()) {
                // What another machine runs is known once its worker reports it.
                let why = if host == &config.service.host {
                    role.unmet_need(HostKind::of(own_os()))
                        .map(|why| format!("hosts {host:?}: {why}"))
                } else {
                    config.remote_role_refusal(name, host)
                };
                if let Some(why) = why {
                    return Err(serde::de::Error::custom(format!("[roles.{name}] {why}")));
                }
            }
        }
        if config.identity.enforce == Enforce::On && in_process {
            return Err(serde::de::Error::custom(format!(
                "[identity] enforce = \"on\" while yardd runs jobs and checks as its own \
                 children, which makes them admin: give host {} a worker_token, or use \
                 \"off\" or \"warn\"",
                config.service.host
            )));
        }
        if config.identity.enforce == Enforce::On {
            let mut accounts = BTreeMap::new();
            for (name, role) in config
                .roles
                .iter()
                .flatten()
                .filter(|(_, role)| role.activations)
            {
                let account = role.account.as_deref().ok_or_else(|| serde::de::Error::custom(format!(
                    "[roles.{name}] has activations on with no account: set account to a distinct role user, or turn enforce down"
                )))?;
                if account == "yard"
                    || crate::accounts::user(account).is_some_and(|(uid, _)| {
                        crate::accounts::user("yard").is_some_and(|(yard_uid, _)| uid == yard_uid)
                    })
                {
                    return Err(serde::de::Error::custom(format!(
                        "[roles.{name}] account {account:?} is yardd's user: set account to a distinct role user, or turn enforce down"
                    )));
                }
                let key = crate::accounts::user(account)
                    .map(|(uid, _)| format!("uid:{uid}"))
                    .unwrap_or_else(|| format!("name:{account}"));
                if let Some(first) = accounts.insert(key, name) {
                    return Err(serde::de::Error::custom(format!(
                        "[roles.{name}] account {account:?} is also used by [roles.{first}]: set account to a distinct role user, or turn enforce down"
                    )));
                }
            }
        }
        if let Some(path) = &mut config.client.token_file {
            resolve(path);
        }
        if let Some(own) = &config.service.own_repo
            && !config.repos.contains_key(own)
        {
            return Err(serde::de::Error::custom(format!(
                "[service] own_repo {own:?} is not one of [repos]"
            )));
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
        for (name, repo) in &config.repos {
            match repo.role.as_deref() {
                None => {
                    return Err(serde::de::Error::custom(format!(
                        "[repos.\"{name}\"] has no role: every repo names the role that \
                         owns it, role = \"<role>\" (docs/design/parks.md, section 2)"
                    )));
                }
                Some(role) if !config.role_names().contains(&role) => {
                    return Err(serde::de::Error::custom(format!(
                        "[repos.\"{name}\"] role = {role:?} names no configured role"
                    )));
                }
                Some(_) => {}
            }
        }
        // Before the routes that fall back to it, so an error names this key.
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
        let unset = config.chief().unwrap_or(filer).to_string();
        config.alerts.fill(&unset);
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
        routes::check(&config).map_err(serde::de::Error::custom)?;
        if config.alerts.owner_after_minutes == 0 {
            return Err(serde::de::Error::custom(
                "[alerts] owner_after_minutes is 0: it is at least 1",
            ));
        }
        if config.alerts.present_minutes == 0 {
            return Err(serde::de::Error::custom(
                "[alerts] present_minutes is 0: it is at least 1",
            ));
        }
        for (name, repo) in &config.repos {
            if let Some(report) = &repo.report
                && !config.role_names().contains(&report.owner.as_str())
            {
                return Err(serde::de::Error::custom(format!(
                    "[repos.{name:?}.report] owner = {:?} names no configured role",
                    report.owner
                )));
            }
        }
        if let Some(console) = &config.console {
            if let Some(role) = &console.yardd_replies_to
                && !config.role_names().contains(&role.as_str())
            {
                return Err(serde::de::Error::custom(format!(
                    "[console] yardd_replies_to = {role:?} names no configured role"
                )));
            }
            if let Some(role) = &console.app_reports
                && !config.role_names().contains(&role.as_str())
            {
                return Err(serde::de::Error::custom(format!(
                    "[console] app_reports = {role:?} names no configured role"
                )));
            }
            if console.workflow_diff_max_lines < 20 {
                return Err(serde::de::Error::custom(format!(
                    "[console] workflow_diff_max_lines is {}: it is at least 20",
                    console.workflow_diff_max_lines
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
        Ok(config)
    }

    pub fn lease(&self) -> Duration {
        self.lease_override
            .unwrap_or(Duration::from_secs(self.lease_secs))
    }

    pub(crate) fn merge_lock_lease(&self) -> Duration {
        self.merge_lock_lease_override
            .unwrap_or(Duration::from_secs(self.merge_lock_lease_secs))
    }

    /// The roles a tools deploy's note and alerts go to: `[tools] notify`,
    /// else every role.
    pub(crate) fn tools_notify(&self) -> Vec<String> {
        match self.tools.as_ref().and_then(|tools| tools.notify.clone()) {
            Some(roles) => roles,
            None => self.role_names().into_iter().map(str::to_string).collect(),
        }
    }

    /// The chief of staff, the one role with `chief = true` (roles.md
    /// section 1), by name.
    pub(crate) fn chief(&self) -> Option<&str> {
        self.roles
            .iter()
            .flatten()
            .find(|(_, role)| role.chief)
            .map(|(name, _)| name.as_str())
    }

    /// The harness that serves `model`, by name.
    pub(crate) fn harness_for(&self, model: &str) -> Option<(&str, &Harness)> {
        self.harness
            .iter()
            .find(|(_, harness)| harness.serves(model))
            .map(|(name, harness)| (name.as_str(), harness))
    }

    /// Whether a ticket model list has an entry served by this harness.
    pub(crate) fn carries_harness(&self, name: &str) -> bool {
        self.models.steps().iter().any(|(_, step)| {
            Tier::ALL
                .iter()
                .flat_map(|tier| step.get(*tier))
                .any(|entry| {
                    self.harness_for(&entry.model)
                        .is_some_and(|(serving, _)| serving == name)
                })
        })
    }

    /// The entry named `model` that `[models]` lists or `[[models.pool]]`
    /// holds, the pool's first: what `yard role add --model` puts in a new
    /// role's `model` (`docs/design/roles.md`, Amendment 2026-12-09).
    pub(crate) fn model_entry(&self, model: &str) -> Option<Model> {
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
            // Cursor's program is now Grok Build: say what took its place.
            if name == "cursor" {
                return Err(
                    "[harness.cursor]: yard has no driver for harness \"cursor\": \
                            use \"grok\" (Grok Build, the program `grok`)"
                        .to_string(),
                );
            }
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
        let roles = self.roles.iter().flatten().flat_map(|(name, role)| {
            role.model_steps()
                .into_iter()
                .map(move |(key, step)| (format!("[roles.{name}] {key}"), step))
        });
        for (name, role) in self.roles.iter().flatten() {
            if role.prompt_cache.is_none() {
                continue;
            }
            let on_claude = role
                .model_steps()
                .iter()
                .flat_map(|(_, step)| Tier::ALL.iter().flat_map(|tier| step.get(*tier)))
                .any(|entry| {
                    self.harness_for(&entry.model)
                        .is_some_and(|(harness, _)| harness == "claude")
                });
            if !on_claude {
                return Err(format!(
                    "[roles.{name}] prompt_cache is set, but no model of its model step runs \
                     on Claude Code: the key is for a role with a model on [harness.claude]"
                ));
            }
        }
        let owner_steps = self.roles.iter().flatten().flat_map(|(name, role)| {
            role.owner_threads.iter().flat_map(move |owner| {
                owner
                    .entries()
                    .map(move |(key, step)| (format!("[roles.{name}] owner_threads.{key}"), step))
            })
        });
        for (place, step) in steps.chain(roles).chain(owner_steps) {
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

    pub(crate) fn check_timeout(&self) -> Duration {
        Duration::from_secs(self.jobs.check_timeout_secs)
    }

    /// The briefs a job of a ticket in `repo` reads: `[jobs] briefs`, with
    /// the repo's own `briefs` over it, file by file (repos.md, "A repo's
    /// own briefs"). A repo not configured reads `[jobs] briefs` alone.
    pub(crate) fn briefs_for(&self, repo: &str) -> crate::briefs::Briefs {
        let own = self.repos.get(repo).and_then(|repo| repo.briefs.as_deref());
        crate::briefs::Briefs::new(&self.jobs.briefs, own)
    }

    /// `repo`'s check timeout, or the global one.
    pub(crate) fn repo_check_timeout(&self, repo: &Repo) -> Duration {
        repo.check_timeout_secs
            .map_or_else(|| self.check_timeout(), Duration::from_secs)
    }

    /// `repo`'s base-run timeout, or its check timeout.
    pub(crate) fn repo_base_timeout(&self, repo: &Repo) -> Duration {
        repo.base_timeout_secs
            .map_or_else(|| self.repo_check_timeout(repo), Duration::from_secs)
    }

    /// `repo`'s check environment names, or the global ones.
    pub(crate) fn repo_check_env(&self, repo: &Repo) -> Vec<String> {
        repo.check_env
            .clone()
            .unwrap_or_else(|| self.jobs.check_env.clone())
    }

    pub(crate) fn job_timeout(&self) -> Duration {
        Duration::from_secs(self.jobs.job_timeout_secs)
    }
}

/// Why `[hosts.<name>] reserve` does not load: a repo the config does not
/// name, or holds that sum past the host's `lanes` (repos.md section 5,
/// "Lanes held for a repo").
pub(super) fn check_reserve(
    name: &str,
    host: &Host,
    repos: &BTreeMap<String, Repo>,
) -> Result<(), String> {
    if let Some(repo) = host.reserve.keys().find(|repo| !repos.contains_key(*repo)) {
        return Err(format!(
            "[hosts.{name}] reserve names {repo}, which is not a configured repo"
        ));
    }
    let held: u64 = host.reserve.values().map(|n| u64::from(*n)).sum();
    if held > u64::from(host.lanes) {
        return Err(format!(
            "[hosts.{name}] reserve holds {held} lanes, more than the host's {} lanes",
            host.lanes
        ));
    }
    Ok(())
}

/// The keys of `[hosts]` or `[roles]`, in the order the file gives them.
/// Read as key spans, so a comment on a header or any valid TOML spelling of
/// the key does not change the order.
pub(super) fn table_order(text: &str, table: &str) -> Result<Vec<String>, toml::de::Error> {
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

/// The files in the tree of `origin/<branch>` as last fetched into the clone
/// at `clone`, or `None` when there is no clone there or git cannot list it.
/// Read from the fetched ref, not the checkout: yardd never advances a
/// clone's checkout, so its index can be far behind the branch.
fn tracked_files(clone: &Path, branch: &str) -> Option<Vec<String>> {
    if !clone.is_dir() {
        return None;
    }
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(clone)
        .args(["ls-tree", "-r", "--name-only", "-z"])
        .arg(format!("refs/remotes/origin/{branch}"))
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Some(
        text.split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_string)
            .collect(),
    )
}
