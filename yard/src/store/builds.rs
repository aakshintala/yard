//! Each build that held a slot (`docs/design/repos.md`, section 6): the
//! `builds` table outlives the slot's hold, so `GET /api/system` can give,
//! per repo and host over the last 7 days, checks per merged ticket, check
//! and base run times, slot time and waits, peak build memory and the builds
//! jobs ran through `yard slot run`.

use std::collections::{BTreeMap, HashSet};

use rusqlite::params;

use super::rounds::nearest_rank;
use super::{SlotHold, Store, StoreError};
use crate::ports::job_runner::BuildMeasure;

/// The window the figures cover.
pub const BUILD_DAYS: i64 = 7;

/// How long a build is kept: past the window, so a ticket that merged in it
/// still counts the checks it ran before it.
const BUILD_KEEP_DAYS: i64 = 30;

const DAY_MS: i64 = 86_400_000;

/// A median, or mean, and a 90th percentile or most.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pair<T> {
    pub mid: T,
    pub high: T,
}

/// One repo's builds on one host over the window. A figure with nothing to
/// give it is `None`.
#[derive(Debug, Clone, PartialEq)]
pub struct RepoHostBuilds {
    pub repo: String,
    pub host: String,
    /// Checks per ticket merged in the window: mean and 90th percentile.
    pub checks_per_ticket: Option<Pair<f64>>,
    /// A check's own run, and its base run: median and 90th percentile, ms.
    pub check_ms: Option<Pair<i64>>,
    pub base_ms: Option<Pair<i64>>,
    /// The slot time its builds held within the window, ms.
    pub held_ms: i64,
    /// How long a check waited for its slot: median and 90th percentile, ms.
    pub wait_ms: Option<Pair<i64>>,
    /// Peak memory of a build: median and most, MB. A build that ended
    /// before its first sample is left out.
    pub peak_mem_mb: Option<Pair<i64>>,
    /// Builds jobs ran through `yard slot run`, and the slot time they held
    /// within the window, ms.
    pub job_builds: u32,
    pub job_slot_ms: i64,
}

impl Store {
    /// Record the build a hold just kept begins, and forget builds past
    /// [`BUILD_KEEP_DAYS`].
    pub(super) fn note_build(&self, hold: &SlotHold) -> Result<(), StoreError> {
        let now = self.now().0;
        let kind = match hold.until_ms {
            None => "check",
            Some(_) => "job",
        };
        self.conn.execute(
            "INSERT INTO builds (key, host, repo, ticket, kind, taken_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![hold.key, hold.host, hold.repo, hold.ticket, kind, now],
        )?;
        self.conn.execute(
            "DELETE FROM builds WHERE taken_ms < ?1",
            [now - BUILD_KEEP_DAYS * DAY_MS],
        )?;
        Ok(())
    }

    /// The build under `key` freed its slot now.
    pub(super) fn note_build_freed(&self, key: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE builds SET freed_ms = ?2 WHERE key = ?1 AND freed_ms IS NULL",
            params![key, self.now().0],
        )?;
        Ok(())
    }

    /// The latest build under `key` waited `waited_ms` for its slot.
    pub fn note_build_wait(&self, key: &str, waited_ms: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE builds SET waited_ms = ?2
             WHERE id = (SELECT MAX(id) FROM builds WHERE key = ?1)",
            params![key, waited_ms],
        )?;
        Ok(())
    }

    /// Keep what the latest build under `key` measured; a field not measured
    /// leaves what is kept.
    pub fn note_build_measure(&self, key: &str, measure: &BuildMeasure) -> Result<(), StoreError> {
        if *measure == BuildMeasure::default() {
            return Ok(());
        }
        let stored =
            |value: Option<u64>| value.map(|value| i64::try_from(value).unwrap_or(i64::MAX));
        self.conn.execute(
            "UPDATE builds SET peak_mem_mb = COALESCE(?2, peak_mem_mb),
                    run_ms = COALESCE(?3, run_ms), base_ms = COALESCE(?4, base_ms)
             WHERE id = (SELECT MAX(id) FROM builds WHERE key = ?1)",
            params![
                key,
                stored(measure.peak_mem_mb),
                stored(measure.run_ms),
                stored(measure.base_ms)
            ],
        )?;
        Ok(())
    }

    /// Each repo and host with a build that held its slot in the
    /// [`BUILD_DAYS`] to now, by repo then host.
    pub fn repo_host_builds(&self) -> Result<Vec<RepoHostBuilds>, StoreError> {
        let now = self.now().0;
        let since = now - BUILD_DAYS * DAY_MS;
        let merged: HashSet<i64> = self
            .conn
            .prepare(
                "SELECT DISTINCT ticket_id FROM events WHERE name = 'merge.done' AND at >= ?1",
            )?
            .query_map([since], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut statement = self.conn.prepare(
            "SELECT repo, host, ticket, kind, waited_ms, taken_ms, freed_ms, run_ms, base_ms,
                    peak_mem_mb
             FROM builds ORDER BY id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(Row {
                repo: row.get(0)?,
                host: row.get(1)?,
                ticket: row.get(2)?,
                check: row.get::<_, String>(3)? == "check",
                waited_ms: row.get(4)?,
                taken_ms: row.get(5)?,
                freed_ms: row.get(6)?,
                run_ms: row.get(7)?,
                base_ms: row.get(8)?,
                peak_mem_mb: row.get(9)?,
            })
        })?;
        let mut groups: BTreeMap<(String, String), Vec<Row>> = BTreeMap::new();
        for row in rows {
            let row = row?;
            groups
                .entry((row.repo.clone(), row.host.clone()))
                .or_default()
                .push(row);
        }
        let mut out = Vec::new();
        for ((repo, host), rows) in groups {
            // A ticket merged in the window counts every check it ran here,
            // in the window or before it.
            let mut per_ticket: BTreeMap<i64, i64> = BTreeMap::new();
            for row in rows.iter().filter(|row| row.check) {
                if let Some(ticket) = row.ticket.filter(|ticket| merged.contains(ticket)) {
                    *per_ticket.entry(ticket).or_default() += 1;
                }
            }
            let within: Vec<&Row> = rows
                .iter()
                .filter(|row| {
                    row.taken_ms <= now && row.freed_ms.is_none_or(|freed| freed >= since)
                })
                .collect();
            if within.is_empty() {
                continue;
            }
            let held = |row: &&Row| row.freed_ms.unwrap_or(now).min(now) - row.taken_ms.max(since);
            let checks = || within.iter().filter(|row| row.check);
            let jobs: Vec<&&Row> = within.iter().filter(|row| !row.check).collect();
            out.push(RepoHostBuilds {
                repo,
                host,
                checks_per_ticket: mean_p90(per_ticket.into_values().collect()),
                check_ms: median_p90(checks().filter_map(|row| row.run_ms).collect()),
                base_ms: median_p90(checks().filter_map(|row| row.base_ms).collect()),
                held_ms: within.iter().map(held).map(|ms| ms.max(0)).sum(),
                wait_ms: median_p90(checks().filter_map(|row| row.waited_ms).collect()),
                peak_mem_mb: median_most(within.iter().filter_map(|row| row.peak_mem_mb).collect()),
                job_builds: u32::try_from(jobs.len()).unwrap_or(u32::MAX),
                job_slot_ms: jobs.iter().map(|row| held(row).max(0)).sum(),
            });
        }
        Ok(out)
    }
}

struct Row {
    repo: String,
    host: String,
    ticket: Option<i64>,
    check: bool,
    waited_ms: Option<i64>,
    taken_ms: i64,
    freed_ms: Option<i64>,
    run_ms: Option<i64>,
    base_ms: Option<i64>,
    peak_mem_mb: Option<i64>,
}

fn median_p90(mut values: Vec<i64>) -> Option<Pair<i64>> {
    values.sort_unstable();
    (!values.is_empty()).then(|| Pair {
        mid: nearest_rank(&values, 50),
        high: nearest_rank(&values, 90),
    })
}

fn median_most(mut values: Vec<i64>) -> Option<Pair<i64>> {
    values.sort_unstable();
    (!values.is_empty()).then(|| Pair {
        mid: nearest_rank(&values, 50),
        high: values[values.len() - 1],
    })
}

fn mean_p90(mut values: Vec<i64>) -> Option<Pair<f64>> {
    values.sort_unstable();
    (!values.is_empty()).then(|| Pair {
        mid: values.iter().sum::<i64>() as f64 / values.len() as f64,
        high: nearest_rank(&values, 90) as f64,
    })
}

#[cfg(test)]
mod tests;
