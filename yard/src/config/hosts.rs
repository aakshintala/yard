//! `[hosts.<name>]`, `[github]`, `[jobs]`, `[harnesses]` and `[models]`.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Host {
    /// Optional: what people see in place of the host's key (contracts.md,
    /// Config). Default the key.
    #[serde(default)]
    pub(crate) display_name: Option<String>,
    /// How many lanes may run at once.
    pub(crate) lanes: u32,
    /// How many builds and checks may run at once, apart from lanes.
    pub(crate) builds: u32,
    /// Optional: how many model jobs may run at once (worker.md section
    /// 6a). Absent, the lane cap is the job cap.
    #[serde(default)]
    pub(crate) jobs: Option<u32>,
    /// `reserve = { "<owner/repo>" = <n> }`: n of the host's lanes held for
    /// that repo (repos.md section 5, "Lanes held for a repo"). A held lane
    /// the repo has no ticket waiting for goes to another repo's ticket;
    /// once the repo has one waiting, it takes the next lane that frees on
    /// the host ahead of every other repo. The holds sum to at most `lanes`,
    /// and each names a configured repo. Default none.
    #[serde(default)]
    pub(crate) reserve: BTreeMap<String, u32>,
    /// Optional: the file holding the token this host's worker registers
    /// with. Set, the host's jobs run through its worker; absent, in `yardd`.
    #[serde(default)]
    pub(crate) worker_token: Option<PathBuf>,
    /// A rented host has no worker until renting is implemented.
    #[serde(default)]
    pub(crate) rented: Option<super::rentals::RentedHost>,
    /// For a host that runs in `yardd`, the guards `worker.toml` sets for a
    /// worker's host (repos.md section 5): the disks a build writes to,
    /// besides the lanes disk (`worktrees`, 20 GB unless an entry names it).
    #[serde(default)]
    pub(crate) disks: Vec<crate::gauges::DiskFloor>,
    /// The floor on available memory, in percent. Default 10.
    #[serde(default = "crate::gauges::default_min_avail_mem_pct")]
    pub(crate) min_avail_mem_pct: u32,
    /// The ceiling on memory pressure, Linux only. Default none.
    #[serde(default)]
    pub(crate) max_mem_pressure: Option<u32>,
    /// The ceiling on the 10-second CPU pressure, Linux only: past it the
    /// host takes no ticket and starts no build, and its builds start 30
    /// seconds apart (repos.md, Amendment 2026-12-12). Default none.
    #[serde(default)]
    pub(crate) max_cpu_pressure: Option<u32>,
    /// The `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` each check on this
    /// host gets, unless its `check_env` names them; none divides the
    /// host's cores by its `builds` cap (repos.md section 5 and Amendment
    /// 2026-12-12). A worker's host takes `worker.toml`'s. Default none.
    #[serde(default)]
    pub(crate) build_threads: Option<u32>,
    /// Free space on the lanes disk, in GB, under which idle worktrees'
    /// build output is cleared before a launch (repos.md section 5).
    /// In effect the threshold is the higher of this and the lanes disk's
    /// `min_free_gb` (D-438-2). Set here, it is the threshold of a host
    /// with a worker too, in place of the worker's (yardd applies it to each
    /// heartbeat's reading). Unset: the worker's value, or 30 for a host that
    /// runs in process. Default none.
    #[serde(default)]
    pub(crate) clear_below_gb: Option<u64>,
    /// Optional: whether a running job on this host is given messages
    /// (`docs/design/harness.md` section 2, "The path"). False answers each
    /// `ended`, so a decision or a note reaches the next brief instead.
    /// Default true.
    #[serde(default = "yes")]
    pub(crate) send_mid_run: bool,
    /// For a host that runs in `yardd`, the `RUST_TEST_THREADS` each model
    /// job it launches gets (worker.md section 6c); 0 sets nothing. A
    /// worker's host takes `worker.toml`'s. Default 4.
    #[serde(default = "default_test_threads")]
    pub(crate) test_threads: u32,
    /// How many split checks' `check_test` may run at once on this host, in
    /// test slots apart from its build slots (ci-throughput.md section 5).
    /// 0 runs a split check's both halves in its build slot. Default 0.
    #[serde(default)]
    pub(crate) test_slots: u32,
    /// The `NEXTEST_TEST_THREADS` a test slot's `check_test` gets: the
    /// cores it is promised. Default none, which sets nothing.
    #[serde(default)]
    pub(crate) test_slot_threads: Option<u32>,
    /// The most tickets of this host that may wait on GitHub's checks (`ci`,
    /// `ci_queued`) without a lane (worker.md section 6a). Past it a waiting
    /// ticket keeps its lane; 0 lets none give it up. Default half the lane
    /// cap in effect, rounded down.
    #[serde(default)]
    pub(crate) ci_released: Option<u32>,
}

/// The `RUST_TEST_THREADS` a lane's model job gets when its host sets none
/// (worker.md section 6c).
pub(crate) fn default_test_threads() -> u32 {
    4
}

impl Host {
    /// `host`'s `test_threads`; the default for a host the config does not
    /// list.
    pub(crate) fn test_threads_of(config: &Config, host: &str) -> u32 {
        config
            .hosts
            .get(host)
            .map_or_else(default_test_threads, |h| h.test_threads)
    }

    /// `host`'s `ci_released` while its lane cap in effect is `lanes`; 0 for
    /// a host the config does not list.
    pub(crate) fn ci_released_of(config: &Config, host: &str, lanes: u32) -> u32 {
        config
            .hosts
            .get(host)
            .map_or(0, |h| h.ci_released.unwrap_or(lanes / 2))
    }

    /// `host`'s `build_threads`; none for a host the config does not list.
    pub(crate) fn build_threads_of(config: &Config, host: &str) -> Option<u32> {
        config.hosts.get(host).and_then(|h| h.build_threads)
    }

    /// `host`'s `send_mid_run`; true for a host the config does not list,
    /// such as the review worker's.
    pub(crate) fn sends_mid_run(config: &Config, host: &str) -> bool {
        config.hosts.get(host).is_none_or(|h| h.send_mid_run)
    }

    /// The guards yardd keeps for this host when it runs in process.
    pub(crate) fn guards(&self) -> crate::gauges::Guards {
        crate::gauges::Guards {
            disks: self.disks.clone(),
            min_avail_mem_pct: self.min_avail_mem_pct,
            max_mem_pressure: self.max_mem_pressure,
            max_cpu_pressure: self.max_cpu_pressure,
            clear_below_gb: self
                .clear_below_gb
                .unwrap_or_else(crate::gauges::default_clear_below_gb),
        }
    }
}

/// `gauges` as yardd holds them for `host`: its `[hosts.<name>]`
/// `clear_below_gb` in place of the worker's reading when set, else the
/// reading as sent (repos.md section 5). Yardd applies it to each heartbeat,
/// so a reload of `yard.toml` takes effect at the next one.
pub fn clear_below_applied(
    config: &Config,
    host: &str,
    mut gauges: crate::gauges::Gauges,
) -> crate::gauges::Gauges {
    if let Some(set) = config.hosts.get(host).and_then(|h| h.clear_below_gb) {
        gauges.clear_below_gb = set;
    }
    gauges
}

/// The GitHub API and yard's Apps: one that does everything, or two, where
/// the review status is posted through the second (identities.md, section 5,
/// "One App in place of two").
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GitHub {
    /// The API root: `https://api.github.com` for github.com.
    pub(crate) api: String,
    pub(crate) agents: App,
    /// The App that posts results on an install with two. Left out, or with
    /// the `app_id` of `agents`, the install has one App.
    #[serde(default)]
    pub(crate) reviewer: Option<App>,
    /// The logins yard's App had before a move to another App. Yard finds
    /// its own earlier issues by them.
    #[serde(default)]
    pub(crate) earlier_logins: Vec<String>,
    /// Optional personal credential, read only by yardd.
    #[serde(default)]
    pub(crate) outside: Option<Outside>,
    /// Seconds between two reads of each configured repo's issues (move.md
    /// section 5); 0 reads them on every tick.
    #[serde(default = "default_issue_poll_secs")]
    pub(crate) issue_poll_secs: u64,
}

impl GitHub {
    /// The App results are posted through.
    pub(crate) fn posting(&self) -> &App {
        self.reviewer.as_ref().unwrap_or(&self.agents)
    }

    /// Whether one App does everything.
    pub(crate) fn one_app(&self) -> bool {
        self.posting().app_id == self.agents.app_id
    }

    /// Each App once, with its table's name. One App is `agents`.
    pub(crate) fn apps(&self) -> Vec<(&'static str, &App)> {
        let mut apps = vec![("agents", &self.agents)];
        if !self.one_app() {
            apps.push(("reviewer", self.posting()));
        }
        apps
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Outside {
    pub(crate) key_credential: String,
}

fn default_issue_poll_secs() -> u64 {
    300
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct App {
    pub(crate) app_id: u64,
    /// The App's private key file. Read at use, never copied. For tests and
    /// the scratch setup; the box uses `key_credential`.
    #[serde(default)]
    pub(crate) key_path: Option<PathBuf>,
    /// The name of the App's key in `$CREDENTIALS_DIRECTORY`, where
    /// systemd's `LoadCredential=` puts it for `yardd` alone. The config
    /// load does not read it; `yardd` does, at startup.
    #[serde(default)]
    pub(crate) key_credential: Option<String>,
}

impl App {
    /// The key file: `key_path`, or `key_credential` in
    /// `$CREDENTIALS_DIRECTORY`. An error when that is unset.
    pub(crate) fn key_file(&self) -> Result<PathBuf, String> {
        let dir = std::env::var_os("CREDENTIALS_DIRECTORY").map(PathBuf::from);
        self.key_file_in(dir.as_deref())
    }

    /// [`App::key_file`] with `dir` as `$CREDENTIALS_DIRECTORY`.
    pub(crate) fn key_file_in(&self, dir: Option<&Path>) -> Result<PathBuf, String> {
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
    pub(crate) briefs: PathBuf,
    /// The directory of `ticket.md` and `pr.md` (descriptions.md, section
    /// 7). Unset: `templates` beside the config, and the shipped file for
    /// one not there.
    #[serde(default)]
    pub(crate) templates: Option<PathBuf>,
    /// The root of the temp dirs checks and activations run with, one each.
    pub(crate) check_tmp: PathBuf,
    /// How long a check may run before it is killed and fails.
    pub(crate) check_timeout_secs: u64,
    /// How long a model job may run before it is cancelled and fails. At
    /// least 1.
    #[serde(
        default = "default_job_timeout_secs",
        deserialize_with = "at_least_one_second"
    )]
    pub(crate) job_timeout_secs: u64,
    /// How many days a harness keeps the session file of a lane's author
    /// session, where the harness has a setting for it
    /// (`docs/design/pipeline.md`, section 4). At least 1.
    #[serde(
        default = "default_session_keep_days",
        deserialize_with = "keep_days_at_least_one"
    )]
    pub(crate) session_keep_days: u64,
    /// Maximum number of files kept from a helper's output directory.
    #[serde(
        default = "default_output_max_files",
        deserialize_with = "positive_output_limit"
    )]
    pub(crate) output_max_files: u64,
    /// Maximum size of one helper output file, in MB.
    #[serde(
        default = "default_output_max_mb",
        deserialize_with = "positive_output_limit"
    )]
    pub(crate) output_max_mb: u64,
    /// Maximum combined size of helper output files, in MB.
    #[serde(
        default = "default_output_total_mb",
        deserialize_with = "positive_output_limit"
    )]
    pub(crate) output_total_mb: u64,
    /// Days to retain helper outputs on yardd's host.
    #[serde(
        default = "default_output_keep_days",
        deserialize_with = "positive_output_limit"
    )]
    pub(crate) output_keep_days: u64,
    /// The transcript size, in tokens, under which a session past its
    /// harness's cache TTL is still resumed; over it a fresh session starts
    /// with a handoff (`docs/design/pipeline.md`, section 4, "The
    /// session-age rule").
    #[serde(default = "default_resume_max_tokens")]
    pub(crate) resume_max_tokens: u64,
    /// The same limit for a role's session (roles.md section 10): past the
    /// harness's cache TTL, a session over it starts fresh with a handoff.
    /// A role's session is smaller than a lane's to rewrite, so it is lower.
    #[serde(default = "default_role_resume_max_tokens")]
    pub(crate) role_resume_max_tokens: u64,
    /// Environment names the check inherits besides `PATH`, `HOME`, `USER`,
    /// `LANG`, `CARGO_HOME` and `RUSTUP_HOME`.
    #[serde(default)]
    pub(crate) check_env: Vec<String>,
    /// The `PATH` model jobs and the check run with, and a bare harness
    /// program is looked up on. Required and not empty: nothing of
    /// `yardd`'s own `PATH` reaches a job (settings.md, "What a check runs
    /// with"). Absent, the load fails with [`no_jobs_path`].
    #[serde(default)]
    pub path: String,
    /// How long a harness may give no output before it is
    /// stopped. At least 1.
    #[serde(default = "default_idle_secs")]
    pub(crate) idle_secs: u64,
    /// The same while a tool the model called runs. At least 1.
    #[serde(default = "default_tool_idle_secs")]
    pub(crate) tool_idle_secs: u64,
    /// The activation check's command; `yardd` adds the tool's name and
    /// `--program`. No role starts on a version of its tool that has not
    /// passed it (harness.md, "When a tool updates"). Unset, the version
    /// first seen goes on and later ones are held. `[]` turns the hold off.
    #[serde(default)]
    pub(crate) activation_check: Option<Vec<String>>,
}

fn default_output_max_files() -> u64 {
    40
}
fn default_output_max_mb() -> u64 {
    4
}
fn default_output_total_mb() -> u64 {
    32
}
fn default_output_keep_days() -> u64 {
    7
}

fn positive_output_limit<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u64, D::Error> {
    use serde::de::Error;
    match u64::deserialize(deserializer)? {
        0 => Err(D::Error::custom("output limit must be at least 1")),
        value => Ok(value),
    }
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
    /// How long, in minutes, the provider keeps a session's prompt cache
    /// warm after its last turn: inside it a session is resumed, whatever
    /// its size (`docs/design/pipeline.md`, section 4, "The session-age
    /// rule"). Unset, the driver's default cache lifetime.
    #[serde(default)]
    pub cache_ttl_minutes: Option<u64>,
}

fn default_resume_max_tokens() -> u64 {
    crate::session_age::DEFAULT_RESUME_MAX_TOKENS
}

fn default_role_resume_max_tokens() -> u64 {
    crate::session_age::DEFAULT_ROLE_RESUME_MAX_TOKENS
}

fn yes() -> bool {
    true
}

impl Harness {
    /// The cache TTL of the harness named `name`: its `cache_ttl_minutes`,
    /// else the TTL known for that harness.
    pub(crate) fn cache_ttl(&self, name: &str) -> std::time::Duration {
        let secs = self
            .cache_ttl_minutes
            .map(|minutes| minutes.saturating_mul(60))
            .unwrap_or_else(|| harness::Driver::default_cache_ttl_secs(name));
        std::time::Duration::from_secs(secs)
    }

    /// Whether it serves `model`: one of its `models` is the name or a
    /// prefix of it.
    pub(crate) fn serves(&self, model: &str) -> bool {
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
    pub(crate) review: Step,
    pub(crate) behaviour: Step,
    pub(crate) questions: Step,
    pub(crate) fix: Step,
    pub(crate) verify: Step,
    /// `[[models.pool]]`: model entries a set list may name, each taken
    /// whole by its name (`docs/design/settings.md`, "The pool"). Kept:
    /// only the file adds one.
    #[serde(default)]
    pub(crate) pool: Vec<Model>,
    /// Whether a review must come from another model family
    /// (`docs/design/models.md`, section 3).
    #[serde(default)]
    pub review_family: ReviewFamily,
}

/// `[models] review_family`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewFamily {
    /// A review never runs on a family that wrote the change.
    #[default]
    Different,
    /// Another family is taken first, and an author's when none is usable.
    PreferDifferent,
}

impl Models {
    /// The `display` of the entry a `kind` job's recorded `model` came from:
    /// the entry on that step's list for the `tier` the job ran under whose
    /// recorded identity is `model` (`<model>:<effort>` for an entry with an
    /// effort, the model alone for one without). No other step's or tier's
    /// entry is read; `None` when that entry names no display, and for a
    /// kind the console does not name.
    pub(crate) fn display(&self, kind: JobKind, tier: Tier, model: &str) -> Option<&str> {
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

    /// The list of a `kind` job, by tier; `None` for a kind with none. A
    /// plan job runs on the build list and a plan-verify job on the verify
    /// list, unless its node names another (`docs/design/models.md`,
    /// section 1).
    pub(crate) fn of(&self, kind: JobKind) -> Option<&Step> {
        Some(match kind {
            JobKind::Diagnose => &self.diagnose,
            JobKind::Build | JobKind::Plan => &self.build,
            JobKind::PlanVerify => &self.verify,
            JobKind::Review => &self.review,
            JobKind::Behaviour => &self.behaviour,
            JobKind::Questions => &self.questions,
            JobKind::Fix => &self.fix,
            JobKind::Verify => &self.verify,
            _ => return None,
        })
    }

    /// Every step, by its key.
    pub(super) fn steps(&self) -> [(&'static str, &Step); 7] {
        [
            ("diagnose", &self.diagnose),
            ("build", &self.build),
            ("review", &self.review),
            ("behaviour", &self.behaviour),
            ("questions", &self.questions),
            ("fix", &self.fix),
            ("verify", &self.verify),
        ]
    }

    /// The steps whose families wrote the change, and those that must run on
    /// another family.
    fn authors(&self) -> [&Step; 2] {
        [&self.build, &self.fix]
    }

    /// A review, behaviour or verify list with no entry of a family outside
    /// every build and fix list could reach a review nobody may run. Under
    /// `prefer_different` any list may run it, so none is refused.
    pub(super) fn check_families(&self) -> Result<(), String> {
        if self.review_family == ReviewFamily::PreferDifferent {
            return Ok(());
        }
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
    pub(crate) fn get(&self, tier: Tier) -> &[Model] {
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
    match list.first() {
        None => Err(E::custom("a model list with no entry")),
        Some(first) if first.equal => Err(E::custom(format!(
            "the first entry of a model list, {:?}, is marked equal: \
             the mark means equal to the entry before it",
            first.model
        ))),
        Some(_) => Ok(list),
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
    pub(crate) fn get(&self, tier: Tier) -> &T {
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
    /// Legacy entry label; the serving harness is resolved from the model
    /// and `[harness.<name>]` for ticket marks.
    #[serde(default, deserialize_with = "harness_name")]
    pub harness: Option<String>,
    /// As good as the entry before it on its list: among such neighbours a
    /// pick takes the one whose subscription has most to spare
    /// (`docs/design/models.md`, section 3). It is the list's, not the
    /// model's: a first entry has none, nor has a pool row.
    #[serde(default)]
    pub equal: bool,
}

impl Model {
    /// The provider the entry draws on: its own, or `model:<model>`.
    pub(crate) fn provider(&self) -> String {
        match &self.provider {
            Some(provider) => provider.clone(),
            None => format!("model:{}", self.model),
        }
    }

    /// The entry as a job records its model: `<model>:<effort>`, or the
    /// model alone when the entry has no effort.
    pub(crate) fn recorded(&self) -> String {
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

pub(super) fn default_lease_secs() -> u64 {
    2 * 60 * 60
}

/// The shortest merge lock lease. The keeper renews at a third of it, and
/// can fail for up to its 5 second busy wait after that tick, so a request
/// sent just before it reports failure has two thirds of the lease less 5
/// seconds left: more than the merge request's 30 second timeout only from
/// 60 seconds.
pub(crate) const MIN_MERGE_LOCK_LEASE_SECS: u64 = 60;

pub(super) fn default_merge_lock_lease_secs() -> u64 {
    60
}

pub(super) fn default_dispatch_stop_after() -> u32 {
    5
}
