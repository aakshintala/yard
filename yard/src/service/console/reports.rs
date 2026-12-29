//! `GET /api/reports?range=` (console-api.md, "Reports"): which ranges it
//! takes, and its reply.
//!
//! Holds: the range and the repo in the query, and the reply's shape. `standing` is the
//! other reports on the page, `GET /api/reports/standing`.
//!
//! Edit it for: a range, or a field of the reply. What a figure counts is
//! `store/report_figures.rs`.

use serde_json::{Value, json};

use super::files::percent_decode;
use crate::config::Config;
use crate::store::{Store, StoreError};

pub(crate) mod standing;

/// The days of `range=week|30d|90d` in `query`; `None` for another range or
/// none.
pub(super) fn range_days(query: &str) -> Option<usize> {
    let range = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("range="))?;
    match range {
        "week" => Some(7),
        "30d" => Some(30),
        "90d" => Some(90),
        _ => None,
    }
}

/// The `repo=` of `query`: `Ok(None)` when it has none, and `Err` for one
/// `config` does not name.
pub(super) fn chosen_repo(query: &str, config: &Config) -> Result<Option<String>, ()> {
    let Some(asked) = query.split('&').find_map(|pair| pair.strip_prefix("repo=")) else {
        return Ok(None);
    };
    percent_decode(asked)
        .filter(|repo| config.repos.contains_key(repo))
        .map(Some)
        .ok_or(())
}

pub(super) fn week(
    store: &Store,
    days: usize,
    repo: Option<&str>,
    config: &Config,
) -> Result<Value, StoreError> {
    let figures = store.report_figures(days, repo)?;
    let range = match days {
        7 => "week",
        30 => "30d",
        _ => "90d",
    };
    let mut repos: Vec<_> = config.repos.keys().collect();
    repos.sort();
    Ok(json!({
        "range": range,
        "repos": repos,
        "days": figures.days,
        "lead_time": figures.lead_time,
        "findings": figures.findings,
        "jobs_without_cost": figures.jobs_without_cost,
        "not_tied_usd": figures.not_tied_usd,
    }))
}
