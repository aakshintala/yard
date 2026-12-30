//! Passive quota policy, defaults and pure pattern validation below configuration.

use serde::Deserialize;
use std::collections::BTreeMap;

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
    pub fn check(&self) -> Result<(), String> {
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
