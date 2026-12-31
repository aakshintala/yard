//! The Cost section of a status note's facts pack (`docs/design/roles.md`,
//! section 3, "The status note"; t-1589): whether the repo's cost is news,
//! and the figures when it is.
//!
//! Holds: the rule, the figures of a period, the section's text.
//!
//! Edit it for: what makes cost news, and what the pack says about it.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::params;

use super::{DAY_MS, WEEK_MS};
use crate::store::{Store, StoreError};
use crate::values::ids::Timestamp;

/// Cost is news when the last 24 hours' spend, and its spend per merged
/// ticket, are each at least this many times those of the 7 days before.
const NEWS: f64 = 1.25;

const AS_EXPECTED: &str = "As expected: leave cost out of the note.";

/// One repo's jobs and merges over a span of time.
#[derive(Default)]
pub(super) struct Period {
    pub(super) spend: f64,
    pub(super) merged: u32,
    /// The `fix.done` events of the tickets merged in the span.
    fix_rounds: u32,
    by_kind: BTreeMap<String, f64>,
    by_model: BTreeMap<String, f64>,
}

impl Period {
    fn per_merge(&self) -> Option<f64> {
        (self.merged > 0).then(|| self.spend / f64::from(self.merged))
    }
}

/// The last 24 hours and the 7 days before them, as of one time.
pub(super) struct Compared {
    pub(super) day: Period,
    pub(super) week: Period,
    /// Whether the repo's first job is at least 7 days old.
    seasoned: bool,
}

impl Compared {
    fn news(&self) -> bool {
        let Some(before) = self.week.per_merge() else {
            return false;
        };
        let spend_up = self.day.spend > 0.0 && self.day.spend >= NEWS * self.week.spend / 7.0;
        // With nothing merged, spend alone decides.
        self.seasoned && spend_up && self.day.per_merge().is_none_or(|now| now >= NEWS * before)
    }
}

impl Store {
    /// The Cost section of the pack of a note started at `started`, the last
    /// settled note having been started at `last`. A rise that note already
    /// had under 24 hours ago is not news again. Each note is judged as of
    /// its own start, however late its pack is built, so the next note works
    /// out the same answer for it.
    pub(super) fn cost_section(
        &self,
        repo: &str,
        started: Timestamp,
        last: Option<Timestamp>,
    ) -> Result<String, StoreError> {
        let compared = self.compared(repo, started)?;
        if !compared.news() {
            return Ok(AS_EXPECTED.to_string());
        }
        if let Some(at) = last.filter(|at| started.0 - at.0 < DAY_MS)
            && self.compared(repo, at)?.news()
        {
            return Ok(AS_EXPECTED.to_string());
        }
        Ok(render(&compared))
    }

    /// The two periods as they stood at `as_of`.
    pub(super) fn compared(&self, repo: &str, as_of: Timestamp) -> Result<Compared, StoreError> {
        let day_start = as_of.0 - DAY_MS;
        let first: Option<i64> = self.conn.query_row(
            "SELECT MIN(j.started_at)
             FROM jobs j LEFT JOIN runs r ON r.id = j.run_id LEFT JOIN tickets t ON t.id = r.ticket_id
             WHERE t.repo = ?1 OR (j.run_id IS NULL AND j.kind = 'helper' AND j.slot_repo = ?1)",
            [repo],
            |row| row.get(0),
        )?;
        Ok(Compared {
            // The end is exclusive: `as_of` itself is in the last 24 hours.
            day: self.period(repo, day_start, as_of.0 + 1, as_of)?,
            week: self.period(repo, day_start - WEEK_MS, day_start, as_of)?,
            seasoned: first.is_some_and(|at| at <= as_of.0 - WEEK_MS),
        })
    }

    /// The jobs `repo` started and the tickets it merged from `from` up to
    /// `to`. A job's cost is recorded when it ends, so one that had not ended
    /// before `as_of` counts as $0, whatever its row says now.
    fn period(
        &self,
        repo: &str,
        from: i64,
        to: i64,
        as_of: Timestamp,
    ) -> Result<Period, StoreError> {
        let mut period = Period::default();
        let mut jobs = self.conn.prepare(
            "SELECT j.kind, COALESCE(j.model, '(model not recorded)'),
                    CASE WHEN j.ended_at < ?4 THEN COALESCE(j.cost_usd, 0.0) ELSE 0.0 END
             FROM jobs j LEFT JOIN runs r ON r.id = j.run_id LEFT JOIN tickets t ON t.id = r.ticket_id
             WHERE (t.repo = ?1 OR (j.run_id IS NULL AND j.kind = 'helper' AND j.slot_repo = ?1))
               AND j.started_at >= ?2 AND j.started_at < ?3",
        )?;
        let mut rows = jobs.query(params![repo, from, to, as_of.0])?;
        while let Some(row) = rows.next()? {
            let cost: f64 = row.get(2)?;
            period.spend += cost;
            *period.by_kind.entry(row.get(0)?).or_default() += cost;
            *period.by_model.entry(row.get(1)?).or_default() += cost;
        }
        let (merged, fix_rounds) = self.conn.query_row(
            "WITH merged AS (
                 SELECT DISTINCT e.ticket_id AS id
                 FROM events e JOIN tickets t ON t.id = e.ticket_id
                 WHERE t.repo = ?1 AND e.name = 'merge.done' AND e.at >= ?2 AND e.at < ?3)
             SELECT (SELECT COUNT(*) FROM merged),
                    (SELECT COUNT(*) FROM events
                     WHERE name = 'fix.done' AND ticket_id IN (SELECT id FROM merged))",
            params![repo, from, to],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        period.merged = merged;
        period.fix_rounds = fix_rounds;
        Ok(period)
    }
}

/// The figures of a rise that is news.
fn render(Compared { day, week, .. }: &Compared) -> String {
    let what = if day.merged == 0 {
        "spend is well above the 7 days before, and nothing merged in the last 24 hours"
    } else {
        "spend and spend per merged ticket are both well above the 7 days before"
    };
    format!(
        "News: {what}.\n\
         - Last 24 hours: {}\n\
         - Daily average of the 7 days before: {}\n\n\
         By kind of job (last 24 hours against the daily average before), the largest increase first:\n\
         {}\n\n\
         By model, the same way:\n\
         {}",
        figures(day, 1.0),
        figures(week, 7.0),
        split(&day.by_kind, &week.by_kind),
        split(&day.by_model, &week.by_model),
    )
}

/// One period of `days` days: spend and merges as daily figures.
fn figures(period: &Period, days: f64) -> String {
    let spend = period.spend / days;
    let Some(per_merge) = period.per_merge() else {
        return format!("${spend:.2} spent, nothing merged.");
    };
    let merged = f64::from(period.merged) / days;
    let rounds = f64::from(period.fix_rounds) / f64::from(period.merged);
    format!(
        "${spend:.2} spent, {merged:.1} tickets merged, ${per_merge:.2} per merged ticket, \
         {rounds:.2} fix rounds per merged ticket."
    )
}

/// One line per name of either period, by how much each added.
fn split(day: &BTreeMap<String, f64>, week: &BTreeMap<String, f64>) -> String {
    let names: BTreeSet<&String> = day.keys().chain(week.keys()).collect();
    let mut rows: Vec<(&String, f64, f64)> = names
        .into_iter()
        .map(|name| {
            let now = day.get(name).copied().unwrap_or_default();
            let before = week.get(name).copied().unwrap_or_default() / 7.0;
            (name, now, before)
        })
        .collect();
    rows.sort_by(|a, b| (b.1 - b.2).total_cmp(&(a.1 - a.2)));
    rows.iter()
        .map(|(name, now, before)| format!("- {name}: ${now:.2} against ${before:.2}"))
        .collect::<Vec<_>>()
        .join("\n")
}
