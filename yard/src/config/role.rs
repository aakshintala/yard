//! `[roles.<name>]`: one role's settings, its grants, and `[identity]`.

use super::*;

/// One role's settings (`docs/design/roles.md`, section 1).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Role {
    /// Skills selected for role runs; an absent key selects none.
    #[serde(default)]
    pub(crate) skills:
        Option<std::collections::BTreeMap<String, crate::values::pipeline::SkillUse>>,
    /// The charter file, relative to the config file. Needed to build a
    /// brief; a role table from before briefs has none.
    #[serde(default)]
    pub(crate) charter: Option<PathBuf>,
    /// Config load fails when the charter is larger.
    #[serde(default = "default_charter_max_bytes")]
    pub(crate) charter_max_bytes: usize,
    /// `[roles] authority_max_bytes`, put on each role by config load.
    #[serde(skip, default = "authority::default_max_bytes")]
    pub(crate) authority_max_bytes: usize,
    /// Whether the table sets `effort`, a key it no longer has: the effort
    /// is the picked entry's, on the `model` step. Set, config load fails.
    #[serde(default, rename = "effort", deserialize_with = "present")]
    pub(crate) effort_set: bool,
    /// Open commitments the role may have at most.
    #[serde(default = "default_commitments_cap")]
    pub(crate) commitments_cap: u32,
    /// Budget for the rendered `always` lessons: adding one past it is
    /// refused.
    #[serde(default = "default_part_max_bytes")]
    pub(crate) lessons_always_max_bytes: usize,
    /// Budget for the rendered matched lessons: the rest are left out.
    #[serde(default = "default_part_max_bytes")]
    pub(crate) lessons_matched_max_bytes: usize,
    /// Budget for the rendered commitments, brief part 4.
    #[serde(default = "default_part_max_bytes")]
    pub(crate) commitments_max_bytes: usize,
    /// Budget for the subject, brief part 6.
    #[serde(default = "default_subject_max_bytes")]
    pub(crate) subject_max_bytes: usize,
    /// Budget for the decisions, brief part 7.
    #[serde(default = "default_decisions_max_bytes")]
    pub(crate) decisions_max_bytes: usize,
    /// Budget for the headlines of what the role's other sessions wrote
    /// (section 10, Headlines).
    #[serde(default = "default_headlines_max_bytes")]
    pub(crate) headlines_max_bytes: usize,
    /// Budget for the role's newest journal lines in a brief (section 10).
    #[serde(default = "default_journal_max_bytes")]
    pub(crate) journal_max_bytes: usize,
    /// Budget for the journal lines written on the brief's own session that
    /// the newest lines leave out (section 10).
    #[serde(default = "default_journal_session_max_bytes")]
    pub(crate) journal_session_max_bytes: usize,
    /// Budget for the factory's state, brief part 8.
    #[serde(default = "default_factory_max_bytes")]
    pub(crate) factory_max_bytes: usize,
    /// Hard cap on a brief: the part budgets must sum within it.
    #[serde(default = "default_brief_max_bytes")]
    pub(crate) brief_max_bytes: usize,
    /// Park reasons this role takes in place of the default taker
    /// (`docs/design/parks.md`, section 2). A reason may be on one role's
    /// list only.
    #[serde(default)]
    pub(crate) parks: Vec<String>,
    /// Who ratifies a major decision of the role's own area when `--to` is
    /// left out (roles.md section 2b). Unset, the chief
    /// (`Config::ratifiers`).
    #[serde(default)]
    pub(crate) ratifier: Option<String>,
    /// Grants the role holds beyond the shared set (identities.md section
    /// 1). No role holds one without this.
    #[serde(default)]
    pub(crate) may: Vec<Grant>,
    /// Grants the role does not hold, whatever its `may` says.
    #[serde(default)]
    pub(crate) may_not: Vec<Grant>,
    /// The models the role's session runs on (`docs/design/models.md`,
    /// section 1): a list, one table, or a table of the three tiers, as a
    /// `[models]` step. Absent, the role has none configured.
    #[serde(default)]
    pub(crate) model: Option<Step>,
    /// Whether `yardd` starts the role's activations (roles.md, section 3).
    /// Off, the role is a long session and starts none.
    #[serde(default = "default_activations")]
    pub(crate) activations: bool,
    /// Whether the role is the chief of staff (roles.md section 1): the one
    /// role that runs `yard job run`, and `--edit`, outside an activation
    /// (harness.md section 1, t-1211). Needs `activations = false`; at most
    /// one role has it.
    #[serde(default)]
    pub(crate) chief: bool,
    /// The tokens the role's activations may spend in a day. A role's tag
    /// of an activating role without one is refused, and a role's post to
    /// one starts nothing, so two roles cannot start each other without a
    /// bound.
    #[serde(default)]
    pub(crate) max_tokens_per_day: Option<u64>,
    /// Triggers that start a `due` activation with no commitment
    /// (roles.md, section 3): a commitment trigger form, with `*` for any
    /// ticket, or `ticket:*:new`.
    #[serde(default)]
    pub(crate) wake_on: Vec<String>,
    /// The most of the role's activations that run at once (section 5).
    #[serde(default = "default_max_parallel")]
    pub(crate) max_parallel: u32,
    /// An activation still running after this long is stopped, end reason
    /// `timeout`.
    #[serde(default = "default_activation_max_minutes")]
    pub(crate) activation_max_minutes: u64,
    /// A live session attached to a topic with no heartbeat for this long
    /// is detached (section 8).
    #[serde(default = "default_attach_stale_secs")]
    pub(crate) attach_stale_secs: u64,
    /// The self-improvement run's period, in hours (section 4): a run is
    /// due at each hour since the epoch this divides. `0` turns it off.
    #[serde(default = "default_improve_every_hours")]
    pub(crate) improve_every_hours: u64,
    /// Hard cap on a self-improvement run's brief: its input budgets must
    /// sum within it.
    #[serde(default = "default_improve_brief_max_bytes")]
    pub(crate) improve_brief_max_bytes: usize,
    /// The context size at which the harness compacts a session (section
    /// 10), set on each activation job. Claude Code takes no less than
    /// [`MIN_COMPACT_WINDOW_TOKENS`], so config load refuses less.
    #[serde(default = "default_compact_window_tokens")]
    pub(crate) compact_window_tokens: u64,
    /// The characters of one command's output a role session reads inline
    /// (roles.md section 1), set on each activation job as
    /// `BASH_MAX_OUTPUT_LENGTH`. None leaves Claude Code's own limit. Config
    /// load refuses a value outside [`MIN_COMMAND_OUTPUT_CHARS`] to
    /// [`MAX_COMMAND_OUTPUT_CHARS`].
    #[serde(default)]
    pub(crate) command_output_max_chars: Option<u64>,
    /// Whether the harness runs `yard activation compact-note` and
    /// `restore` at a compaction. Without them a session whose last turn
    /// read more than half the window is not resumed (section 10).
    #[serde(default = "default_activations")]
    pub(crate) compaction_hooks: bool,
    /// Budget for the subject's newest posts `yard activation restore`
    /// prints after the subject header.
    #[serde(default = "default_restore_posts_max_bytes")]
    pub(crate) restore_posts_max_bytes: usize,
    /// The Claude Code tools exposed to this role; unset keeps its defaults.
    #[serde(default)]
    pub(crate) tools: Option<Vec<String>>,
    /// The prompt cache lifetime of a Claude Code activation, `"5m"` or `"1h"`
    /// (roles.md section 1). Unset is `1h`, which sets nothing. Config load
    /// refuses it when no model of the role runs on Claude Code.
    #[serde(default)]
    pub(crate) prompt_cache: Option<String>,
    /// The model of a run by what woke it (roles.md, "The model of a
    /// session").
    #[serde(default)]
    pub(crate) wake_models: WakeModels,
    /// Settings reserved for owner threads; not used to select runs yet.
    #[serde(default)]
    pub(crate) owner_threads: Option<OwnerThreads>,
    /// Keep the role's fixed part in the prompt cache: for this many minutes
    /// after its last five-minute-cache session ends, `yardd` sends one small
    /// request whenever its model's sessions have been quiet for four and a
    /// half minutes. Unset: off (roles.md section 1).
    #[serde(default)]
    pub(crate) keep_cache_warm_minutes: Option<u64>,
    /// Cache lifetimes by the wake of each run.
    #[serde(default)]
    pub(crate) wake_cache: WakeCache,
    /// Default execution machine; absent means `[service] host`.
    #[serde(default)]
    pub(crate) host: Option<String>,
    /// The machines new work may be placed on, first choice first, instead
    /// of `host` (role-machines.md section 1).
    #[serde(default)]
    pub(crate) hosts: Option<Vec<String>>,
    /// The system a machine of `hosts` must report.
    #[serde(default, deserialize_with = "role_hosts::needs")]
    pub(crate) needs: Vec<HostKind>,
    /// The account this role's sessions and plain helpers run in, through
    /// that account's own runner. Unset preserves the local shared account.
    #[serde(default)]
    pub(crate) account: Option<String>,
    /// The socket of `account`'s runner, where it is not
    /// [`Role::runner_socket`]'s default.
    #[serde(default)]
    pub(crate) runner: Option<PathBuf>,
    /// `[roles.<name>.machines.<host>]`: the role's account on each other
    /// host it may be placed on (role-machines.md section 2).
    #[serde(default)]
    pub(crate) machines: BTreeMap<String, RoleMachine>,
}

/// A role's account on another host, as `deploy/provision-role.py` set it up
/// there: the administrator copies what it printed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RoleMachine {
    pub(crate) account: String,
    /// The account's uid on that host, which `yardd` cannot look up.
    pub(crate) uid: u32,
    /// The account runner's socket on that host.
    pub(crate) runner: PathBuf,
    pub(crate) policy_digest: String,
}

impl RoleMachine {
    fn check(&self) -> Result<(), &'static str> {
        if !account_name(&self.account) {
            return Err("account is the name of a user of that host");
        }
        if self.uid == 0 {
            return Err("uid is the account's, never root's");
        }
        if !self.runner.is_absolute() {
            return Err("runner is the absolute path of the account runner's socket");
        }
        if self.policy_digest.len() != 64
            || !self
                .policy_digest
                .bytes()
                .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err("policy_digest is the 64 hex digits the provisioner printed");
        }
        Ok(())
    }
}

fn account_name(account: &str) -> bool {
    !account.is_empty() && !account.contains('/') && account.trim() == account
}

/// Cache settings by wake, including topics independently of posts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct WakeCache {
    pub(crate) reminder: Option<String>,
    pub(crate) alert: Option<String>,
    pub(crate) status: Option<String>,
    pub(crate) post: Option<String>,
    pub(crate) topic: Option<String>,
    pub(crate) wake_on: Option<String>,
    pub(crate) park: BTreeMap<String, String>,
}

impl WakeCache {
    pub(crate) fn entries(&self) -> Vec<(String, &str)> {
        [
            ("reminder", &self.reminder),
            ("alert", &self.alert),
            ("status", &self.status),
            ("post", &self.post),
            ("topic", &self.topic),
            ("wake_on", &self.wake_on),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.as_deref().map(|v| (key.to_string(), v)))
        .chain(
            self.park
                .iter()
                .map(|(key, value)| (format!("park.{key}"), value.as_str())),
        )
        .collect()
    }
}

/// `[roles.<name>.wake_models]`: each entry has the form of `model`. A wake
/// with no entry runs on `model`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct WakeModels {
    pub(crate) reminder: Option<Step>,
    pub(crate) alert: Option<Step>,
    pub(crate) status: Option<Step>,
    pub(crate) status_prep: Option<Step>,
    pub(crate) post: Option<Step>,
    pub(crate) topic: Option<Step>,
    pub(crate) wake_on: Option<Step>,
    /// By park reason.
    pub(crate) park: BTreeMap<String, Step>,
}

impl WakeModels {
    /// Each entry set, by its key as written: `reminder`,
    /// `park.job_failed`.
    pub(crate) fn entries(&self) -> Vec<(String, &Step)> {
        [
            ("reminder", &self.reminder),
            ("alert", &self.alert),
            ("status", &self.status),
            ("status_prep", &self.status_prep),
            ("post", &self.post),
            ("topic", &self.topic),
            ("wake_on", &self.wake_on),
        ]
        .into_iter()
        .filter_map(|(key, step)| Some((key.to_string(), step.as_ref()?)))
        .chain(
            self.park
                .iter()
                .map(|(reason, step)| (format!("park.{reason}"), step)),
        )
        .collect()
    }
}

/// Owner-thread model entries, independent of wake models.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerThreads {
    pub(crate) start: String,
    pub(crate) haiku: Option<Step>,
    pub(crate) sonnet: Option<Step>,
    pub(crate) opus: Option<Step>,
    /// Cache lifetime for covered owner threads, independent of wake cache.
    pub(crate) prompt_cache: Option<String>,
}

impl OwnerThreads {
    pub(crate) fn entries(&self) -> impl Iterator<Item = (&'static str, &Step)> {
        [
            ("haiku", &self.haiku),
            ("sonnet", &self.sonnet),
            ("opus", &self.opus),
        ]
        .into_iter()
        .filter_map(|(key, step)| step.as_ref().map(|step| (key, step)))
    }
}

/// The values `prompt_cache` takes (roles.md section 1).
pub(crate) const PROMPT_CACHE_VALUES: [&str; 2] = ["5m", "1h"];

/// The smallest `command_output_max_chars`. Claude Code's `bashOutputMaxChars`
/// setting is documented as clamped to 4000 through 128000; the env var's
/// floor is not documented, so this one follows the setting (unverified
/// against a run).
pub(crate) const MIN_COMMAND_OUTPUT_CHARS: u64 = 4_000;

/// The largest `command_output_max_chars`: `BASH_MAX_OUTPUT_LENGTH`'s
/// documented maximum (Claude Code's environment variables reference).
pub(crate) const MAX_COMMAND_OUTPUT_CHARS: u64 = 150_000;

/// The smallest `compact_window_tokens` Claude Code accepts.
pub(crate) use crate::values::pipeline::MIN_COMPACT_WINDOW_TOKENS;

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
            skills: None,
            charter: None,
            charter_max_bytes: default_charter_max_bytes(),
            authority_max_bytes: authority::default_max_bytes(),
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
            ratifier: None,
            may: Vec::new(),
            may_not: Vec::new(),
            model: None,
            activations: default_activations(),
            chief: false,
            max_tokens_per_day: None,
            wake_on: Vec::new(),
            max_parallel: default_max_parallel(),
            activation_max_minutes: default_activation_max_minutes(),
            attach_stale_secs: default_attach_stale_secs(),
            improve_every_hours: default_improve_every_hours(),
            improve_brief_max_bytes: default_improve_brief_max_bytes(),
            compact_window_tokens: default_compact_window_tokens(),
            command_output_max_chars: None,
            compaction_hooks: default_activations(),
            restore_posts_max_bytes: default_restore_posts_max_bytes(),
            tools: None,
            prompt_cache: None,
            wake_models: WakeModels::default(),
            owner_threads: None,
            keep_cache_warm_minutes: None,
            wake_cache: WakeCache::default(),
            host: None,
            hosts: None,
            needs: Vec::new(),
            account: None,
            runner: None,
            machines: BTreeMap::new(),
        }
    }
}

pub(crate) use crate::values::authority::Grant;

/// The fixed budgets of brief parts 1 (`briefs/activation.md`) and 9 (the
/// ask), section 6. Part 1 rose from 6,000 when it gained the helper job
/// commands (harness.md H9), to 6,600 for `--seen` (t-364), to 6,700 for the
/// reaction line (t-448), to 7,700 for cards and the path in `{{cards}}`,
/// to 7,800 for `yard topic pass` (t-1142), to 8,300 for the store
/// tables (t-1164), to 8,500 for the owner's agreement-only-post clause
/// and the RATIFIED example (t-1453, D-1453-2), and to 9,300 for the
/// question a keep-list action needs first (t-1452), and to 10,300 for the
/// role names part, 1,000 bytes (`briefs::ROLE_NAMES_MAX_BYTES`, console-api.md,
/// Display names). The subject's default fell by the last three rises, to
/// 26,000. t-2198 then moved guidance to `yard guide` and cut part 1 to
/// 3,500, so that it, the authority file and a charter stay under 10,000.
pub(crate) const PREAMBLE_MAX_BYTES: usize = 3500;
pub(crate) const ASK_MAX_BYTES: usize = 1000;
/// The heading and the blank lines a fixed text part wraps its text in
/// (`## Charter`, a blank line, the text, a blank line). A charter's budget
/// holds them, so config load counts them against `charter_max_bytes`.
pub(crate) const CHARTER_WRAP_BYTES: usize = "## Charter\n\n".len() + "\n\n".len();
/// The least budget a variable part may have: its heading, its empty text
/// and its "left out" lines fit in it, so rendering can hold any budget
/// config load accepts.
pub(crate) const MIN_PART_BYTES: usize = 512;

/// The least `subject_max_bytes` of the triage role: its subject holds
/// `briefs/triage.md` whole, the owner's note and every role's charter line
/// (console-api.md ticket 16).
pub(crate) const MIN_TRIAGE_SUBJECT_BYTES: usize = 8192;
/// The longest a role name or a repo's `owner/name` may be. A left-out line
/// names its role, or its repo, and must fit `MIN_PART_BYTES` with its
/// heading and the other lines of its part, so a longer name is refused at
/// load rather than cut out of a brief.
pub(crate) const MAX_NAME_BYTES: usize = 64;
pub(crate) const MAX_REPO_BYTES: usize = 140;

impl Role {
    /// The socket of this role's own runner: `runner`, or where systemd puts
    /// the account's (`deploy/systemd/yard-role-runner@.service`). `None`
    /// for a role that sets no `account`.
    pub(crate) fn runner_socket(&self) -> Option<PathBuf> {
        let account = self.account.as_ref()?;
        Some(
            self.runner
                .clone()
                .unwrap_or_else(|| Path::new("/run").join(account).join("runner.sock")),
        )
    }

    /// The prompt cache lifetime a Claude Code activation of the role runs
    /// with: `5m` when the role sets it, else `1h` (roles.md section 1).
    pub(crate) fn prompt_cache_setting(&self) -> &'static str {
        match self.prompt_cache.as_deref() {
            Some("5m") => "5m",
            _ => "1h",
        }
    }

    /// Every model list the role's table holds: `model`, then each
    /// `wake_models` entry, by its key.
    pub(crate) fn model_steps(&self) -> Vec<(String, &Step)> {
        self.model
            .iter()
            .map(|step| ("model".to_string(), step))
            .chain(
                self.wake_models
                    .entries()
                    .into_iter()
                    .map(|(key, step)| (format!("wake_models.{key}"), step)),
            )
            .collect()
    }

    /// Each part budget of a brief, by name, in brief order.
    pub(crate) fn part_budgets(&self) -> [(&'static str, usize); 13] {
        [
            ("briefs/activation.md", PREAMBLE_MAX_BYTES),
            ("authority_max_bytes", self.authority_max_bytes),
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
    pub(crate) fn improve_budgets(&self) -> Vec<(&'static str, usize)> {
        crate::improve::INPUTS
            .iter()
            .map(|input| (input.name, crate::improve::budget(input, self)))
            .collect()
    }

    /// Why the role's budgets or charter do not hold, if they do not.
    pub(super) fn check(&self, name: &str, role_part: bool) -> Result<(), String> {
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
        if let Some(owner) = &self.owner_threads {
            if let Some(value) = &owner.prompt_cache
                && !PROMPT_CACHE_VALUES.contains(&value.as_str())
            {
                return Err(format!(
                    "[roles.{name}] owner_threads.prompt_cache is {value:?}: it is \"5m\" or \"1h\""
                ));
            }
            if owner.opus.is_some()
                && self.model.as_ref().is_some_and(|step| {
                    Tier::ALL
                        .iter()
                        .flat_map(|tier| step.get(*tier))
                        .any(|model| model.model.starts_with("claude-"))
                })
            {
                return Err(format!(
                    "[roles.{name}] owner_threads.opus is not allowed when model is Claude"
                ));
            }
            if owner.start != "opus"
                && owner.start != "model"
                && !owner.entries().any(|(key, _)| key == owner.start)
            {
                return Err(format!(
                    "[roles.{name}] owner_threads.start {:?} has no entry",
                    owner.start
                ));
            }
            for (key, step) in owner.entries() {
                for entry in Tier::ALL.iter().flat_map(|tier| step.get(*tier)) {
                    if !entry.model.starts_with("claude-") {
                        return Err(format!(
                            "[roles.{name}] owner_threads.{key}: model {:?} is not a Claude model",
                            entry.model
                        ));
                    }
                }
            }
        }
        let reasons = crate::store::park_reasons();
        if let Some(unknown) = self
            .wake_models
            .park
            .keys()
            .find(|reason| !reasons.contains(reason))
        {
            return Err(format!(
                "[roles.{name}] wake_models.park.{unknown}: {unknown:?} is no park reason \
                 (the reasons are {})",
                reasons.join(", ")
            ));
        }
        for (key, value) in self.wake_cache.entries() {
            if let Some(reason) = key.strip_prefix("park.")
                && !reasons.iter().any(|known| known == reason)
            {
                return Err(format!(
                    "[roles.{name}] wake_cache.{key}: {reason:?} is no park reason"
                ));
            }
            if !PROMPT_CACHE_VALUES.contains(&value) {
                return Err(format!(
                    "[roles.{name}] wake_cache.{key} is {value:?}: it is \"5m\" or \"1h\""
                ));
            }
        }
        if let Some(account) = &self.account
            && !account_name(account)
        {
            return Err(format!(
                "[roles.{name}] account is {account:?}: it is the name of a user of this host"
            ));
        }
        self.check_hosts(name)?;
        for (host, machine) in &self.machines {
            machine
                .check()
                .map_err(|why| format!("[roles.{name}.machines.{host}] {why}"))?;
        }
        if self.runner.is_some() && self.account.is_none() {
            return Err(format!(
                "[roles.{name}] runner is set without account: it is the socket of the \
                 account's runner"
            ));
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
        if let Some(chars) = self.command_output_max_chars
            && !(MIN_COMMAND_OUTPUT_CHARS..=MAX_COMMAND_OUTPUT_CHARS).contains(&chars)
        {
            return Err(format!(
                "[roles.{name}] command_output_max_chars is {chars}: it is \
                 {MIN_COMMAND_OUTPUT_CHARS} to {MAX_COMMAND_OUTPUT_CHARS}"
            ));
        }
        if self.tools.as_ref().is_some_and(|tools| {
            tools.is_empty() || tools.iter().any(|tool| tool.trim().is_empty())
        }) {
            return Err(format!(
                "[roles.{name}] tools must be a nonempty list of nonblank names"
            ));
        }
        if self.keep_cache_warm_minutes == Some(0) {
            return Err(format!(
                "[roles.{name}] keep_cache_warm_minutes is 0: leave it out to keep it off"
            ));
        }
        if let Some(value) = &self.prompt_cache
            && !PROMPT_CACHE_VALUES.contains(&value.as_str())
        {
            return Err(format!(
                "[roles.{name}] prompt_cache is {value:?}: it is \"5m\" or \"1h\""
            ));
        }
        if let Some(path) = &self.charter {
            let size = if role_part {
                std::fs::read_to_string(path)
                    .map_err(|error| format!("[roles.{name}] charter {}: {error}", path.display()))?
                    .len() as u64
            } else {
                authority::charter_size(name, path)?
            };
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
    26000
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
    45
}

/// Who is asking: whether yardd enforces what an actor may do, and the
/// default lifetimes of the tokens it issues.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Identity {
    #[serde(default)]
    pub(crate) enforce: Enforce,
    #[serde(default = "default_role_token_days")]
    pub(crate) role_token_days: u32,
    #[serde(default = "default_worker_token_days")]
    pub(crate) worker_token_days: u32,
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

pub(crate) use crate::values::authority::Enforce;

fn default_role_token_days() -> u32 {
    90
}

/// The shortest `[identity] worker_token_days` a config may set.
pub(crate) const MIN_WORKER_TOKEN_DAYS: u32 = 14;

fn default_worker_token_days() -> u32 {
    30
}
