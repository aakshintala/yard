//! Reports (console-api.md, "Reports"): the week, `GET /api/reports?range=`; the standing
//! reports, `GET /api/reports/standing`; and one repo's latest report whole,
//! `GET /api/reports/standing?repo=<owner>/<name>`.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::topics::escape;
use super::{Fetch, ReadError};

/// The span The week covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Range {
    Week,
    Days30,
    Days90,
}

impl Range {
    pub(crate) const ALL: [Range; 3] = [Range::Week, Range::Days30, Range::Days90];

    /// The value of `range=`.
    pub(crate) fn query(self) -> &'static str {
        match self {
            Range::Week => "week",
            Range::Days30 => "30d",
            Range::Days90 => "90d",
        }
    }

    /// Its name on the page.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Range::Week => "This week",
            Range::Days30 => "30 days",
            Range::Days90 => "90 days",
        }
    }
}

/// `GET <origin>/api/reports?range=<range>`.
pub(crate) fn week(
    fetch: &dyn Fetch,
    origin: &str,
    range: Range,
    repo: Option<&str>,
) -> Result<Week, ReadError> {
    let query = repo
        .map(|r| format!("&repo={}", escape(r)))
        .unwrap_or_default();
    super::read(
        fetch,
        &format!("{origin}/api/reports?range={}{query}", range.query()),
    )
}

/// `GET <origin>/api/reports/standing`: one line per repo with a report owner.
pub(crate) fn standing(fetch: &dyn Fetch, origin: &str) -> Result<Vec<Listed>, ReadError> {
    super::read(fetch, &format!("{origin}/api/reports/standing"))
}

/// `GET <origin>/api/reports/standing?repo=<repo>`: `repo`'s latest report, whole.
pub(crate) fn report(fetch: &dyn Fetch, origin: &str, repo: &str) -> Result<Standing, ReadError> {
    super::read(
        fetch,
        &format!("{origin}/api/reports/standing?repo={}", escape(repo)),
    )
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Week {
    pub(crate) range: String,
    #[serde(default)]
    pub(crate) repos: Vec<String>,
    #[serde(default)]
    pub(crate) not_tied_usd: Option<f64>,
    /// Oldest first, in the owner's time zone.
    #[serde(default)]
    pub(crate) days: Vec<Day>,
    #[serde(default)]
    pub(crate) lead_time: LeadTime,
    /// Review findings over the range, by cause.
    #[serde(default)]
    pub(crate) findings: BTreeMap<String, u32>,
    #[serde(default)]
    pub(crate) jobs_without_cost: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Day {
    /// `YYYY-MM-DD`.
    pub(crate) day: String,
    #[serde(default)]
    pub(crate) merged: u32,
    #[serde(default)]
    pub(crate) filed: u32,
    #[serde(default)]
    pub(crate) parks: BTreeMap<String, u32>,
    #[serde(default)]
    pub(crate) spend_usd: f64,
    #[serde(default)]
    pub(crate) spend_by_kind: Option<KindSpend>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub(crate) struct KindSpend {
    #[serde(default)]
    pub(crate) build: f64,
    #[serde(default)]
    pub(crate) fix: f64,
    #[serde(default)]
    pub(crate) review: f64,
    #[serde(default)]
    pub(crate) prepare: f64,
    #[serde(default)]
    pub(crate) roles: f64,
    #[serde(default)]
    pub(crate) other: f64,
}

impl KindSpend {
    pub(crate) fn values(&self) -> [f64; 6] {
        [
            self.build,
            self.fix,
            self.review,
            self.prepare,
            self.roles,
            self.other,
        ]
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub(crate) struct LeadTime {
    /// `None` when nothing merged in the range.
    #[serde(default)]
    pub(crate) median_hours: Option<f64>,
    #[serde(default)]
    pub(crate) p90_hours: Option<f64>,
}

/// A status: `good`, `watch` or `bad`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum State {
    Good,
    Watch,
    Bad,
}

/// A standing report as the list shows it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Listed {
    pub(crate) repo: String,
    pub(crate) title: String,
    /// The role that wrote it.
    pub(crate) by: String,
    pub(crate) at: i64,
    pub(crate) state: State,
    pub(crate) line: String,
}

/// A standing report whole: the list's fields, then what the write's file held.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Standing {
    pub(crate) repo: String,
    pub(crate) title: String,
    pub(crate) by: String,
    pub(crate) at: i64,
    pub(crate) verdict: Verdict,
    #[serde(default)]
    pub(crate) path: Vec<Stage>,
    #[serde(default)]
    pub(crate) findings: Vec<Finding>,
    #[serde(default)]
    pub(crate) detail: Vec<Detail>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Verdict {
    pub(crate) state: State,
    pub(crate) line: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Stage {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) note: Option<String>,
    #[serde(default)]
    pub(crate) here: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Finding {
    pub(crate) state: State,
    pub(crate) claim: String,
    /// What is being done, or `None`: "Nothing to change."
    #[serde(default)]
    pub(crate) doing: Option<String>,
    #[serde(default)]
    pub(crate) figure: Option<Figure>,
    /// The reasoning, in Markdown.
    #[serde(default)]
    pub(crate) body: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Figure {
    pub(crate) value: f64,
    #[serde(default)]
    pub(crate) unit: String,
    /// Its history, oldest first, when given.
    #[serde(default)]
    pub(crate) series: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Detail {
    pub(crate) name: String,
    pub(crate) summary: String,
    /// In Markdown.
    pub(crate) body: String,
}
