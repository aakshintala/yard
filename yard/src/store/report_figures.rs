//! The figures of `GET /api/reports?range=` (console-api.md, "Reports"), over
//! every repo, for the last calendar days of the owner's time zone.
//!
//! Holds: which days a range covers, and what each day and the whole range
//! count.
//!
//! Edit it for: a figure of the week, or what one counts.

use std::collections::{BTreeMap, HashMap};

use rusqlite::params;
use serde::Serialize;

use super::cards::local_date;
use super::rounds::nearest_rank;
use super::{NOT_STARTED, Store, StoreError, text};
use crate::ports::job_runner::JobKind;
use crate::types::Timestamp;

const DAY_MS: i64 = 86_400_000;
const HOUR_MS: f64 = 3_600_000.0;

/// The figures of one range.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportFigures {
    /// Every day of the range, oldest first.
    pub days: Vec<DayFigures>,
    pub lead_time: LeadTime,
    /// Review findings by cause.
    pub findings: BTreeMap<String, u32>,
    /// Ended jobs with no cost recorded.
    pub jobs_without_cost: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct DayFigures {
    /// `YYYY-MM-DD`.
    pub day: String,
    pub merged: u32,
    pub filed: u32,
    /// Parks that began this day, by reason.
    pub parks: BTreeMap<String, u32>,
    pub spend_usd: f64,
}

/// Hours from filed to merged, over the tickets merged in the range; `None`
/// when none merged.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LeadTime {
    pub median_hours: Option<f64>,
    pub p90_hours: Option<f64>,
}

/// The last `count` calendar dates up to `now`'s, oldest first. Half a day is
/// shorter than any day, so no date is stepped over.
fn last_dates(now: Timestamp, count: usize) -> Vec<String> {
    let mut dates = vec![local_date(now)];
    let mut at = now.0;
    while dates.len() < count {
        at -= DAY_MS / 2;
        let date = local_date(Timestamp(at));
        if dates.last() != Some(&date) {
            dates.push(date);
        }
    }
    dates.reverse();
    dates
}

impl Store {
    /// The figures of the last `count` days, today included.
    pub fn report_figures(&self, count: usize) -> Result<ReportFigures, StoreError> {
        let now = self.now();
        let mut days: Vec<DayFigures> = last_dates(now, count)
            .into_iter()
            .map(|day| DayFigures {
                day,
                ..DayFigures::default()
            })
            .collect();
        let index: HashMap<String, usize> = days
            .iter()
            .enumerate()
            .map(|(n, day)| (day.day.clone(), n))
            .collect();
        let day_of = |at: i64| index.get(&local_date(Timestamp(at))).copied();
        // Earlier than the first day begins; `day_of` makes the exact cut.
        let since = now.0 - (count as i64 + 2) * DAY_MS;

        let mut filed = self
            .conn
            .prepare("SELECT created_at FROM tickets WHERE created_at >= ?1")?;
        for at in filed.query_map(params![since], |row| row.get(0))? {
            if let Some(day) = day_of(at?) {
                days[day].filed += 1;
            }
        }

        let mut merged = self.conn.prepare(
            "SELECT MIN(events.at), tickets.created_at
             FROM events JOIN tickets ON tickets.id = events.ticket_id
             WHERE events.name = 'merge.done'
             GROUP BY events.ticket_id HAVING MIN(events.at) >= ?1",
        )?;
        let mut lead: Vec<i64> = Vec::new();
        let rows = merged.query_map(params![since], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (at, filed_at) = row?;
            if let Some(day) = day_of(at) {
                days[day].merged += 1;
                lead.push(at - filed_at);
            }
        }
        lead.sort_unstable();
        let hours = |p| (!lead.is_empty()).then(|| nearest_rank(&lead, p) as f64 / HOUR_MS);
        let lead_time = LeadTime {
            median_hours: hours(50),
            p90_hours: hours(90),
        };

        for park in self.parks_since(Timestamp(since))?.into_iter().flatten() {
            if let Some(day) = day_of(park.start) {
                *days[day].parks.entry(park.reason).or_default() += 1;
            }
        }

        // A check runs no model and a job that never started used none, so
        // neither lacks a cost (as `Store::jobs_without_cost` counts).
        let mut jobs = self.conn.prepare(
            "SELECT ended_at, cost_usd,
                    kind != ?2 AND reason IS NOT 'not started'
                        AND (log IS NULL OR substr(log, 1, length(?3)) != ?3)
             FROM jobs WHERE ended_at >= ?1",
        )?;
        let mut jobs_without_cost = 0;
        let check = text(&JobKind::Check)?;
        let rows = jobs.query_map(params![since, check, NOT_STARTED], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<f64>>(1)?,
                row.get::<_, bool>(2)?,
            ))
        })?;
        for row in rows {
            let (at, cost, costed_kind) = row?;
            let Some(day) = day_of(at) else { continue };
            match cost {
                Some(cost) => days[day].spend_usd += cost,
                None => jobs_without_cost += u32::from(costed_kind),
            }
        }

        let mut raised = self.conn.prepare(
            "SELECT reviews.at, COALESCE(findings.cause, 'implementation')
             FROM findings JOIN reviews ON reviews.id = findings.review_id
             WHERE reviews.at >= ?1",
        )?;
        let mut findings = BTreeMap::new();
        let rows = raised.query_map(params![since], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (at, cause) = row?;
            if day_of(at).is_some() {
                *findings.entry(cause).or_default() += 1;
            }
        }

        Ok(ReportFigures {
            days,
            lead_time,
            findings,
            jobs_without_cost,
        })
    }
}
