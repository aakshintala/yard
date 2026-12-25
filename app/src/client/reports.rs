//! Reports (console-api.md, "Reports"): the week, `GET /api/reports?range=`; the standing
//! reports, `GET /api/reports/standing`; and one repo's latest report whole,
//! `GET /api/reports/standing?repo=<owner>/<name>`.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::topics::escape;
use super::{Fetch, ReadError};

/// The span The week covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    Week,
    Days30,
    Days90,
}

impl Range {
    pub const ALL: [Range; 3] = [Range::Week, Range::Days30, Range::Days90];

    /// The value of `range=`.
    pub fn query(self) -> &'static str {
        match self {
            Range::Week => "week",
            Range::Days30 => "30d",
            Range::Days90 => "90d",
        }
    }

    /// Its name on the page.
    pub fn name(self) -> &'static str {
        match self {
            Range::Week => "This week",
            Range::Days30 => "30 days",
            Range::Days90 => "90 days",
        }
    }
}

/// `GET <origin>/api/reports?range=<range>`.
pub fn week(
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
pub fn standing(fetch: &dyn Fetch, origin: &str) -> Result<Vec<Listed>, ReadError> {
    super::read(fetch, &format!("{origin}/api/reports/standing"))
}

/// `GET <origin>/api/reports/standing?repo=<repo>`: `repo`'s latest report, whole.
pub fn report(fetch: &dyn Fetch, origin: &str, repo: &str) -> Result<Standing, ReadError> {
    super::read(
        fetch,
        &format!("{origin}/api/reports/standing?repo={}", escape(repo)),
    )
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Week {
    pub range: String,
    #[serde(default)]
    pub repos: Vec<String>,
    #[serde(default)]
    pub not_tied_usd: Option<f64>,
    /// Oldest first, in the owner's time zone.
    #[serde(default)]
    pub days: Vec<Day>,
    #[serde(default)]
    pub lead_time: LeadTime,
    /// Review findings over the range, by cause.
    #[serde(default)]
    pub findings: BTreeMap<String, u32>,
    #[serde(default)]
    pub jobs_without_cost: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Day {
    /// `YYYY-MM-DD`.
    pub day: String,
    #[serde(default)]
    pub merged: u32,
    #[serde(default)]
    pub filed: u32,
    #[serde(default)]
    pub parks: BTreeMap<String, u32>,
    #[serde(default)]
    pub spend_usd: f64,
    #[serde(default)]
    pub spend_by_kind: Option<KindSpend>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct KindSpend {
    #[serde(default)]
    pub build: f64,
    #[serde(default)]
    pub fix: f64,
    #[serde(default)]
    pub review: f64,
    #[serde(default)]
    pub prepare: f64,
    #[serde(default)]
    pub roles: f64,
    #[serde(default)]
    pub other: f64,
}

impl KindSpend {
    pub fn values(&self) -> [f64; 6] {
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
pub struct LeadTime {
    /// `None` when nothing merged in the range.
    #[serde(default)]
    pub median_hours: Option<f64>,
    #[serde(default)]
    pub p90_hours: Option<f64>,
}

/// A status: `good`, `watch` or `bad`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Good,
    Watch,
    Bad,
}

/// A standing report as the list shows it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Listed {
    pub repo: String,
    pub title: String,
    /// The role that wrote it.
    pub by: String,
    pub at: i64,
    pub state: State,
    pub line: String,
}

/// A standing report whole: the list's fields, then what the write's file held.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Standing {
    pub repo: String,
    pub title: String,
    pub by: String,
    pub at: i64,
    pub verdict: Verdict,
    #[serde(default)]
    pub path: Vec<Stage>,
    #[serde(default)]
    pub findings: Vec<Finding>,
    #[serde(default)]
    pub detail: Vec<Detail>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Verdict {
    pub state: State,
    pub line: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Stage {
    pub name: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub here: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Finding {
    pub state: State,
    pub claim: String,
    /// What is being done, or `None`: "Nothing to change."
    #[serde(default)]
    pub doing: Option<String>,
    #[serde(default)]
    pub figure: Option<Figure>,
    /// The reasoning, in Markdown.
    #[serde(default)]
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Figure {
    pub value: f64,
    #[serde(default)]
    pub unit: String,
    /// Its history, oldest first, when given.
    #[serde(default)]
    pub series: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Detail {
    pub name: String,
    pub summary: String,
    /// In Markdown.
    pub body: String,
}
