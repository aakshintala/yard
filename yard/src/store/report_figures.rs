//! The figures of `GET /api/reports?range=` (console-api.md, "Reports"), over
//! every repo or one, for the last calendar days of the owner's time zone.
//!
//! Holds: which days a range covers, what each day and the whole range
//! count, and which kind of work and which repo spend belongs to.
//!
//! Edit it for: a figure of the week, or what one counts.

use std::collections::{BTreeMap, HashMap};

use rusqlite::params;
use serde::Serialize;
use serde_json::Value;

use super::cards::local_date;
use super::rounds::nearest_rank;
use super::{NOT_STARTED, Store, StoreError, text};
use crate::values::ids::Timestamp;
use crate::values::runner::JobKind;

const DAY_MS: i64 = 86_400_000;
const HOUR_MS: f64 = 3_600_000.0;

/// The figures of one range.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportFigures {
    /// Every day of the range, oldest first.
    pub days: Vec<DayFigures>,
    pub(crate) lead_time: LeadTime,
    /// Review findings by cause.
    pub(crate) findings: BTreeMap<String, u32>,
    /// Ended jobs and activations with no cost recorded.
    pub(crate) jobs_without_cost: u32,
    /// The range's spend that belongs to no configured repo; 0 over one
    /// repo.
    pub(crate) not_tied_usd: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct DayFigures {
    /// `YYYY-MM-DD`.
    pub day: String,
    pub merged: u32,
    pub(crate) filed: u32,
    /// Parks that began this day, by reason.
    pub(crate) parks: BTreeMap<String, u32>,
    /// What jobs and activations that ended this day recorded.
    pub(crate) spend_usd: f64,
    /// `spend_usd` by kind of work: the parts add up to it.
    pub(crate) spend_by_kind: KindSpend,
}

/// Spend by kind of work, in the order console-api.md lists the kinds.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub(crate) struct KindSpend {
    pub(crate) build: f64,
    pub(crate) fix: f64,
    pub(crate) review: f64,
    pub(crate) prepare: f64,
    pub(crate) roles: f64,
    /// A kind none of the five takes.
    pub(crate) other: f64,
}

impl KindSpend {
    /// The part a job of `kind`, as the `jobs` table writes it, counts in.
    fn of(&mut self, kind: &str) -> &mut f64 {
        match serde_json::from_value(Value::String(kind.to_string())) {
            Ok(JobKind::Build) => &mut self.build,
            Ok(JobKind::Fix) => &mut self.fix,
            Ok(JobKind::Review | JobKind::Behaviour | JobKind::Verify) => &mut self.review,
            Ok(JobKind::Questions | JobKind::Diagnose | JobKind::Plan | JobKind::PlanVerify) => {
                &mut self.prepare
            }
            Ok(JobKind::Activation | JobKind::Helper) => &mut self.roles,
            Ok(JobKind::Check) | Err(_) => &mut self.other,
        }
    }
}

/// Hours from filed to merged, over the tickets merged in the range; `None`
/// when none merged.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub(crate) struct LeadTime {
    pub(crate) median_hours: Option<f64>,
    pub(crate) p90_hours: Option<f64>,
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
    /// `repo` when the config names it.
    fn configured<'a>(&self, repo: Option<&'a str>) -> Option<&'a str> {
        repo.filter(|repo| self.routing.repo_roles.contains_key(*repo))
    }

    /// The repo of an activation of `role` on a ticket of `ticket_repo`: the
    /// ticket's, else the one repo the role runs; `None` when it runs none or
    /// several.
    fn activation_repo<'a>(&'a self, ticket_repo: Option<&'a str>, role: &str) -> Option<&'a str> {
        if ticket_repo.is_some() {
            return self.configured(ticket_repo);
        }
        let mut runs = self
            .routing
            .repo_roles
            .iter()
            .filter(|(_, runner)| *runner == role);
        match (runs.next(), runs.next()) {
            (Some((repo, _)), None) => Some(repo),
            _ => None,
        }
    }

    /// The figures of the last `count` days, today included, of `repo` or,
    /// with none, of every repo.
    pub fn report_figures(
        &self,
        count: usize,
        repo: Option<&str>,
    ) -> Result<ReportFigures, StoreError> {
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

        let mut filed = self.conn.prepare(
            "SELECT created_at FROM tickets INDEXED BY tickets_filed
             WHERE created_at >= ?1 AND (?2 IS NULL OR repo = ?2)",
        )?;
        for at in filed.query_map(params![since, repo], |row| row.get(0))? {
            if let Some(day) = day_of(at?) {
                days[day].filed += 1;
            }
        }

        // A ticket's merge is its first `merge.done`: one with an earlier
        // record before the range merged before it.
        let mut merged = self.conn.prepare(
            "SELECT MIN(events.at), tickets.created_at
             FROM events INDEXED BY events_merged
             CROSS JOIN tickets ON tickets.id = events.ticket_id
             WHERE events.name = 'merge.done' AND events.at >= ?1
               AND (?2 IS NULL OR tickets.repo = ?2)
               AND NOT EXISTS (SELECT 1 FROM events earlier
                   WHERE earlier.ticket_id = events.ticket_id
                     AND earlier.name = 'merge.done' AND earlier.at < ?1)
             GROUP BY events.ticket_id",
        )?;
        let mut lead: Vec<i64> = Vec::new();
        let rows = merged.query_map(params![since, repo], |row| {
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

        let parks = self.parks_since(Timestamp(since), repo)?;
        for park in parks.into_iter().flatten() {
            if let Some(day) = day_of(park.start) {
                *days[day].parks.entry(park.reason).or_default() += 1;
            }
        }

        let wanted = |of: Option<&str>| repo.is_none() || of == repo;
        let mut jobs_without_cost = 0;
        let mut not_tied_usd = 0.0;
        // `of` is the repo the spend belongs to.
        let mut spend = |day: usize, kind: &str, of: Option<&str>, usd: f64| {
            if !wanted(of) {
                return;
            }
            let figures = &mut days[day];
            figures.spend_usd += usd;
            *figures.spend_by_kind.of(kind) += usd;
            if of.is_none() {
                not_tied_usd += usd;
            }
        };

        // A check runs no model and a job that never started used none, so
        // neither lacks a cost (as `Store::jobs_without_cost` counts), and
        // with none recorded neither is read. A job's ticket is its run's; a
        // helper has no run.
        let mut jobs = self.conn.prepare(
            "SELECT j.ended_at, j.cost_usd,
                    j.kind != ?2 AND j.reason IS NOT 'not started'
                        AND (j.log IS NULL OR substr(j.log, 1, length(?3)) != ?3),
                    j.kind, t.repo,
                    COALESCE(j.slot_repo, json_extract(j.edit, '$.repo')),
                    a.role, parent_ticket.repo
             FROM jobs j INDEXED BY jobs_figured
             LEFT JOIN runs r ON r.id = j.run_id
             LEFT JOIN tickets t ON t.id = r.ticket_id
             LEFT JOIN activations a ON a.id = j.parent
             LEFT JOIN tickets parent_ticket ON parent_ticket.id = a.ticket
             WHERE j.ended_at >= ?1 AND j.ended_at IS NOT NULL
               AND (j.cost_usd IS NOT NULL
                    OR (j.kind != 'check' AND j.reason IS NOT 'not started'))",
        )?;
        let check = text(&JobKind::Check)?;
        let mut rows = jobs.query(params![since, check, NOT_STARTED])?;
        while let Some(row) = rows.next()? {
            let Some(day) = day_of(row.get(0)?) else {
                continue;
            };
            let (cost, costed_kind): (Option<f64>, bool) = (row.get(1)?, row.get(2)?);
            let kind: String = row.get(3)?;
            let ticket: Option<String> = row.get(4)?;
            let named: Option<String> = row.get(5)?;
            let parent: Option<String> = row.get(6)?;
            let parent_ticket: Option<String> = row.get(7)?;
            let of = match ticket.as_deref().or(named.as_deref()) {
                Some(own) => self.configured(Some(own)),
                None => parent
                    .as_deref()
                    .and_then(|role| self.activation_repo(parent_ticket.as_deref(), role)),
            };
            match cost {
                Some(cost) => spend(day, &kind, of, cost),
                None => jobs_without_cost += u32::from(costed_kind && wanted(of)),
            }
        }

        // One figure per session (as `Store::cost_days`): a resumed run that
        // records its session's total so far adds what the total grew by. A
        // run that was settled or stopped in the queue never started.
        let mut activations = self.conn.prepare(
            "SELECT a.ended_at, a.cost_usd,
                    coalesce(a.cost_per_session, 0) = 1 AND a.resumed = 1, a.resumes,
                    a.started_at IS NOT NULL, a.role, t.repo
             FROM activations a LEFT JOIN tickets t ON t.id = a.ticket
             WHERE a.state = 'ended' AND a.ended_at >= ?1",
        )?;
        let activation = text(&JobKind::Activation)?;
        let mut rows = activations.query(params![since])?;
        while let Some(row) = rows.next()? {
            let Some(day) = day_of(row.get(0)?) else {
                continue;
            };
            let (cost, cumulative, resumes): (Option<f64>, bool, Option<i64>) =
                (row.get(1)?, row.get(2)?, row.get(3)?);
            let (started, role): (bool, String) = (row.get(4)?, row.get(5)?);
            let ticket: Option<String> = row.get(6)?;
            let of = self.activation_repo(ticket.as_deref(), &role);
            let Some(cost) = cost else {
                jobs_without_cost += u32::from(started && wanted(of));
                continue;
            };
            let earlier = match cumulative {
                true => self.last_recorded_cost(resumes)?,
                false => 0.0,
            };
            spend(day, &activation, of, cost - earlier);
        }
        let mut raised = self.conn.prepare(
            "SELECT reviews.at, COALESCE(findings.cause, 'implementation')
             FROM findings JOIN reviews ON reviews.id = findings.review_id
             JOIN tickets ON tickets.id = reviews.ticket_id
             WHERE reviews.at >= ?1 AND (?2 IS NULL OR tickets.repo = ?2)",
        )?;
        let mut findings = BTreeMap::new();
        let rows = raised.query_map(params![since, repo], |row| {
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
            not_tied_usd,
        })
    }
}

#[cfg(test)]
mod tests;
