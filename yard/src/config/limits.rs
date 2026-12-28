//! `[limits]` (`docs/design/settings.md`): how many errors, merge
//! refusals or equal events park a ticket, and the spend brake's multiple.
//! Operating settings: the file gives each default, `yard set` the value in
//! force, and a job reads them once when it starts.

use serde::Deserialize;

/// `[limits]`. Each is one-way: a role may only lower it from the file's
/// value, as a higher one loosens a guard ([`Limits::ONE_WAY`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    /// Passes in a row that end in an error before the ticket parks with
    /// `pass_failed`.
    pub pass_errors: u32,
    /// Equal events in a row, or check results in a row on one head with
    /// nothing between but wip saves, before the ticket parks with
    /// `no_progress`.
    pub(crate) no_progress: u32,
    /// Merges GitHub refuses before the ticket parks with `merge_refused`.
    pub(crate) merge_refusals: u32,
    /// The spend brake stops a ticket past this many times the median.
    pub spend_factor: u32,
    /// Days saved work is kept before it is deleted (settings.md). A role may
    /// only raise it.
    pub(crate) saved_work_days: u32,
    /// Seconds a `git` call may run before it is stopped.
    pub(crate) git_timeout_secs: u32,
    /// Seconds a call to GitHub may take before it is given up.
    pub(crate) github_timeout_secs: u32,
}

/// Which way a role may move a one-way key from the file's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OneWay {
    /// Only to the file's value or below.
    Lower,
    /// Only to the file's value or above.
    Raise,
}

impl Limits {
    /// Today's values, which the file and `yard set` replace.
    pub const DEFAULT: Limits = Limits {
        pass_errors: 3,
        no_progress: 3,
        merge_refusals: 5,
        spend_factor: 8,
        saved_work_days: 30,
        git_timeout_secs: 600,
        github_timeout_secs: 30,
    };

    /// Each key with its bound, as `yard set` and a load hold it.
    pub(crate) const BOUNDS: [(&'static str, u32, u32); 6] = [
        ("pass_errors", 1, 20),
        ("no_progress", 2, 20),
        ("merge_refusals", 1, 50),
        ("spend_factor", 1, 20),
        ("git_timeout_secs", 30, 7200),
        ("github_timeout_secs", 5, 300),
    ];

    /// The least `limits.saved_work_days`, which has no upper bound.
    pub(crate) const MIN_SAVED_WORK_DAYS: u32 = 1;

    /// The keys a role may move one way only, and which way.
    pub(crate) const ONE_WAY: [(&'static str, OneWay); 5] = [
        ("limits.pass_errors", OneWay::Lower),
        ("limits.no_progress", OneWay::Lower),
        ("limits.merge_refusals", OneWay::Lower),
        ("limits.spend_factor", OneWay::Lower),
        ("limits.saved_work_days", OneWay::Raise),
    ];

    /// The value of `key`: a name of [`Limits::BOUNDS`], or `saved_work_days`.
    pub(crate) fn get(&self, key: &str) -> Option<u32> {
        Some(match key {
            "pass_errors" => self.pass_errors,
            "no_progress" => self.no_progress,
            "merge_refusals" => self.merge_refusals,
            "spend_factor" => self.spend_factor,
            "saved_work_days" => self.saved_work_days,
            "git_timeout_secs" => self.git_timeout_secs,
            "github_timeout_secs" => self.github_timeout_secs,
            _ => return None,
        })
    }

    /// Each value inside its bound, or the load error naming the first that
    /// is not.
    pub(crate) fn check(&self) -> Result<(), String> {
        for (name, low, high) in Limits::BOUNDS {
            let value = self.get(name).unwrap_or_default();
            if !(low..=high).contains(&value) {
                return Err(format!("[limits] {name} is {value}: it is {low} to {high}"));
            }
        }
        if self.saved_work_days < Limits::MIN_SAVED_WORK_DAYS {
            return Err(format!(
                "[limits] saved_work_days is {}: it is at least {}",
                self.saved_work_days,
                Limits::MIN_SAVED_WORK_DAYS
            ));
        }
        Ok(())
    }
}

impl Default for Limits {
    fn default() -> Limits {
        Limits::DEFAULT
    }
}

/// `[console] stuck_minutes` when none is given: a running job that started
/// longer ago counts as stuck.
pub const DEFAULT_STUCK_MINUTES: u32 = 60;

/// The least `[console] stuck_minutes`.
pub(crate) const MIN_STUCK_MINUTES: u32 = 5;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, testing};
    use std::path::Path;

    fn parse(extra: &str) -> Result<Config, String> {
        Config::parse(&(testing::full("yard.db") + extra), Path::new(""))
            .map_err(|error| error.to_string())
    }

    #[test]
    fn limits_and_stuck_minutes_default_to_todays_values() {
        let config = parse("").unwrap();
        assert_eq!(config.limits.pass_errors, 3);
        assert_eq!(config.limits.no_progress, 3);
        assert_eq!(config.limits.merge_refusals, 5);
        assert_eq!(config.limits.spend_factor, 8);
        assert_eq!(config.stuck_minutes(), 60);
    }

    #[test]
    fn a_limit_is_read_from_the_file_and_held_to_its_bound() {
        let config = parse("\n[limits]\npass_errors = 7\nspend_factor = 2\n").unwrap();
        assert_eq!(config.limits.pass_errors, 7);
        assert_eq!(config.limits.spend_factor, 2);
        assert_eq!(config.limits.no_progress, 3);
        for (name, low, high) in Limits::BOUNDS {
            for value in [low, high] {
                parse(&format!("\n[limits]\n{name} = {value}\n")).unwrap();
            }
            for value in [low - 1, high + 1] {
                let error = parse(&format!("\n[limits]\n{name} = {value}\n")).unwrap_err();
                assert!(
                    error.contains(&format!(
                        "[limits] {name} is {value}: it is {low} to {high}"
                    )),
                    "{error}"
                );
            }
        }
        let error = parse("\n[limits]\nrounds = 3\n").unwrap_err();
        assert!(error.contains("unknown field"), "{error}");
    }
}
