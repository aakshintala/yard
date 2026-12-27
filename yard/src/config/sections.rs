//! The small config tables: `[tools]`, waits, the owner's settings, session
//! logs, the store, quotas, parks, status notes and tickets.

use super::*;

/// A table another module reads from the config's text.
pub(super) fn taken<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
    serde::de::IgnoredAny::deserialize(deserializer).map(|_| ())
}

/// `[tools]` (`docs/design/worker.md`, section 9).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tools {
    /// The tools' repo, `owner/name`: one of `[repos]`.
    pub(crate) repo: String,
    /// The roles a deploy's note and a `tools_failed` alert go to. Absent:
    /// every role.
    #[serde(default)]
    pub(crate) notify: Option<Vec<String>>,
    /// Strings no file under a version's `bin/` may hold: a worker refuses
    /// such a version.
    #[serde(default)]
    pub(crate) forbid: Vec<String>,
}

/// `[waits]` (`docs/design/parks.md`, section 1): when a wait that lasts
/// reaches the role that can act.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Waits {
    /// Minutes a wait condition is open before `yardd` alerts its role.
    #[serde(default = "default_alert_after_minutes")]
    pub(crate) alert_after_minutes: u32,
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

/// The `[owner]` keys removed with the permission prompt (t-1183). The
/// file and `yard set` refuse each by name, saying why.
pub(crate) const REMOVED_OWNER_KEYS: [&str; 2] = ["permission_wait_secs", "permission_open"];

/// Why a key of [`REMOVED_OWNER_KEYS`] is refused.
pub(crate) fn removed_owner_key(key: &str) -> String {
    format!(
        "[owner] {key} is removed: t-1183 took out the permission prompt, \
         so nothing waits on the owner's answer to a tool call; delete the key"
    )
}

/// `[owner]`: what waits on the owner. Its permission keys are gone with
/// the permission prompt (t-1183): [`REMOVED_OWNER_KEYS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerSettings {
    /// Days a topic's `once` record holds, and a pending record waits for
    /// the owner's confirmation, from when it was written: at least 1.
    #[serde(default = "default_once_days")]
    pub(crate) once_days: u32,
}

impl Default for OwnerSettings {
    fn default() -> OwnerSettings {
        OwnerSettings {
            once_days: default_once_days(),
        }
    }
}

/// `[session_log]` (`docs/design/harness.md`, section 3).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionLog {
    /// Days a run's events are kept. Its row stays after, with its counts;
    /// a run of a ticket is kept at least 30 days after the ticket closes.
    #[serde(default = "default_keep_days")]
    pub(crate) keep_days: u64,
    /// Regular expressions whose matches are removed from every event,
    /// beside the built-in shapes.
    #[serde(default)]
    pub(crate) remove: Vec<String>,
    /// A tool's input is cut at this many bytes.
    #[serde(default = "default_tool_input_max_bytes")]
    pub(crate) tool_input_max_bytes: usize,
    /// A tool's result is cut to this many lines (and 2,000 bytes).
    #[serde(default = "default_tool_result_max_lines")]
    pub(crate) tool_result_max_lines: usize,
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
pub(crate) struct StoreSettings {
    /// Days a closed row of `ticket_waits`, `condition_spans` or
    /// `ticket_blocks` is kept:
    /// from 1 to 90, the longest window `GET /api/rounds` takes.
    #[serde(default = "default_wait_days")]
    pub(crate) wait_days: u32,
    /// Days a row of `github_calls` is kept: at least 1.
    #[serde(default = "default_github_call_days")]
    pub(crate) github_call_days: u32,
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
    pub(crate) fn rules(&self) -> crate::session_log::LogRules {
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
    pub(crate) providers: BTreeMap<String, QuotaProvider>,
    /// The quota feed's URL (section 2's "A feed" row): read in the
    /// background while a ticket is open. None reads only jobs.
    #[serde(default)]
    pub(crate) feed: Option<String>,
    /// Seconds between reads of the feed.
    #[serde(default = "default_refresh_secs")]
    pub(crate) refresh_secs: u64,
    /// Minutes a feed reading counts; an older one is `unknown`.
    #[serde(default = "default_max_age_minutes")]
    pub(crate) max_age_minutes: u32,
}

/// `[quota.providers.<name>]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QuotaProvider {
    /// Regular expressions tried for this provider as well as `[quota]`'s.
    #[serde(default)]
    pub(crate) limit_patterns: Vec<String>,
    /// Percent left below which the provider's entries are skipped while
    /// the reading's `left` is known: a provider kept in reserve.
    #[serde(default)]
    pub(crate) min_left: Option<i64>,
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
    pub(super) fn check(&self) -> Result<(), String> {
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
    pub(crate) fn limit(&self, provider: &str, output: &str) -> Option<Option<i64>> {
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
pub(crate) struct Parks {
    /// Hours a park waits with no action from its taker before the owner
    /// hears of it. At least 1.
    #[serde(default = "default_stale_hours")]
    pub(crate) stale_hours: u32,
    /// Minutes a park waits before the owner hears of it while its taker is
    /// not there: no running activation, and no `yard wait --for` open or
    /// returned in the last 60 seconds. At least 1.
    #[serde(default = "default_absent_minutes")]
    pub(crate) absent_minutes: u32,
}

impl Default for Parks {
    fn default() -> Parks {
        Parks {
            stale_hours: default_stale_hours(),
            absent_minutes: default_absent_minutes(),
        }
    }
}

/// `[status]` (`docs/design/roles.md`, section 3, "The status note";
/// t-1181): every `every_hours`, while a repo has had pipeline activity
/// since its last note, `yardd` starts its role's `status` activation. 0
/// turns the schedule off; `yard status --note <repo>` still starts one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StatusNotes {
    #[serde(default = "default_status_every_hours")]
    pub(crate) every_hours: u64,
}

impl Default for StatusNotes {
    fn default() -> StatusNotes {
        StatusNotes {
            every_hours: default_status_every_hours(),
        }
    }
}

fn default_status_every_hours() -> u64 {
    4
}

fn default_stale_hours() -> u32 {
    4
}

fn default_absent_minutes() -> u32 {
    30
}

/// `[tickets]`: who hears of a ticket whose filer is not a role, and how
/// long a title may be.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tickets {
    /// The role sent the missing-part note of a ticket whose filer is not
    /// a configured role (`docs/design/descriptions.md`, section 3). No
    /// default: a role's name is config, and an empty one fails the load.
    #[serde(default)]
    pub(crate) unknown_filer: String,
    /// The longest title, in Unicode characters, that `yard ticket create`
    /// and `yard ticket edit --title` take and yardd files
    /// (`docs/design/descriptions.md`, section 7).
    #[serde(default = "default_title_max")]
    pub(crate) title_max: usize,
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
pub(crate) const DEFAULT_TITLE_MAX: usize = 80;

fn default_title_max() -> usize {
    DEFAULT_TITLE_MAX
}
