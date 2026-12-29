//! Each build that held a slot (`docs/design/repos.md`, section 6): the
//! `builds` table outlives the slot's hold, so `GET /api/system` can give,
//! per repo and host over the last 7 days, checks per merged ticket, check
//! and base run times, slot time and waits, peak build memory and the builds
//! jobs ran through `yard slot run`.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};

use super::rounds::nearest_rank;
use super::{SlotHold, Store, StoreError};
use crate::ports::job_runner::BuildMeasure;

/// The window the figures cover.
pub(crate) const BUILD_DAYS: i64 = 7;

/// How long a freed build is kept: past the window, so a ticket that merged
/// in it still counts the checks it ran before it.
const BUILD_KEEP_DAYS: i64 = 30;

/// How long any build is kept, a ticket that has not merged by then and a
/// hold never freed included.
const BUILD_KEEP_ALL_DAYS: i64 = 90;

const DAY_MS: i64 = 86_400_000;

const WINDOW_BUILDS: &str =
    "SELECT repo, host, kind, waited_ms, taken_ms, freed_ms, run_ms, base_ms,
    peak_mem_mb, rerun_peak_mem_mb, base_peak_mem_mb, claimed_ms, test_peak_mem_mb, test_disk_mb
    FROM builds INDEXED BY builds_freed_taken WHERE freed_ms IS NULL AND taken_ms <= ?1
    UNION ALL
    SELECT repo, host, kind, waited_ms, taken_ms, freed_ms, run_ms, base_ms,
    peak_mem_mb, rerun_peak_mem_mb, base_peak_mem_mb, claimed_ms, test_peak_mem_mb, test_disk_mb
    FROM builds INDEXED BY builds_freed_taken WHERE freed_ms >= ?2 AND taken_ms <= ?1";

const MERGED_CHECK_COUNTS: &str =
    "SELECT repo, host, COUNT(*) FROM builds INDEXED BY builds_check_ticket
    WHERE kind = 'check' AND ticket IN
        (SELECT ticket_id FROM events WHERE name = 'merge.done' AND at >= ?1)
    GROUP BY repo, host, ticket";

mod cache;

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
    pub(crate) host: String,
    /// Checks per ticket merged in the window: mean and 90th percentile.
    pub(crate) checks_per_ticket: Option<Pair<f64>>,
    /// A check's own run, and its base run: median and 90th percentile, ms.
    pub(crate) check_ms: Option<Pair<i64>>,
    pub(crate) base_ms: Option<Pair<i64>>,
    /// The slot time its builds held within the window, ms.
    pub(crate) held_ms: i64,
    /// The part of `held_ms` that counts toward the share: each stretch
    /// between two changes of the host's cap counts at most what the cap
    /// allowed that stretch (all the host's repos together), ms.
    pub busy_ms: i64,
    /// The host's slot time in the window: the builds cap in effect times how
    /// long it was in effect, summed, ms. Zero when no cap is known.
    pub open_ms: i64,
    /// How long a check waited for its slot: median and 90th percentile, ms.
    pub(crate) wait_ms: Option<Pair<i64>>,
    /// Peak memory of a build: median and most, MB. A build that ended
    /// before its first sample is left out.
    pub peak_mem_mb: Option<Pair<i64>>,
    /// Builds jobs ran through `yard slot run`, and the slot time they held
    /// within the window, ms.
    pub job_builds: u32,
    pub(crate) job_slot_ms: i64,
    /// Local passes that looked like a stale cache in the window
    /// ([`cache::CACHE_SUSPECT`]), counted against the host that passed.
    pub(crate) cache_suspect: u32,
    /// The build output model jobs left in the repo's lane worktrees on the
    /// host, as each job's end measured it: median and most, MB. `None`
    /// with no job measured.
    pub worktree_build_mb: Option<Pair<i64>>,
    /// What the test slots of split checks held (ci-throughput.md section 7,
    /// measure 7): the peak memory of a test job and the size of its
    /// checkout, MB, each median and most. `None` with no split check run.
    pub(crate) test_peak_mem_mb: Option<Pair<i64>>,
    pub(crate) test_disk_mb: Option<Pair<i64>>,
}

impl RepoHostBuilds {
    /// A repo and host with no build in the window.
    fn empty(repo: String, host: String) -> Self {
        Self {
            repo,
            host,
            checks_per_ticket: None,
            check_ms: None,
            base_ms: None,
            held_ms: 0,
            busy_ms: 0,
            open_ms: 0,
            wait_ms: None,
            peak_mem_mb: None,
            job_builds: 0,
            job_slot_ms: 0,
            cache_suspect: 0,
            worktree_build_mb: None,
            test_peak_mem_mb: None,
            test_disk_mb: None,
        }
    }
}

impl Store {
    /// Record the build a hold just kept begins, and forget builds past their
    /// keep ([`BUILD_KEEP_DAYS`]). A hold taken with a claim deadline is a
    /// `yard slot run`'s, whatever its timeout; a conductor check's has none.
    pub(super) fn note_build(&self, hold: &SlotHold) -> Result<(), StoreError> {
        let now = self.now().0;
        let kind = match hold.claim_by_ms {
            None => "check",
            Some(_) => "job",
        };
        self.conn.execute(
            "INSERT INTO builds (key, host, repo, ticket, kind, slot, taken_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                hold.key,
                hold.host,
                hold.repo,
                hold.ticket,
                kind,
                hold.slot,
                now
            ],
        )?;
        self.forget_old_builds(now)
    }

    /// Forget builds that no figure can use any more. A freed build is kept
    /// [`BUILD_KEEP_DAYS`], and longer while its ticket may still merge into
    /// the window: its checks count for the ticket then. Any freed build is
    /// forgotten after [`BUILD_KEEP_ALL_DAYS`]; one still holding its slot
    /// never is.
    fn forget_old_builds(&self, now: i64) -> Result<(), StoreError> {
        let since = now - BUILD_DAYS * DAY_MS;
        self.conn.execute(
            "DELETE FROM builds WHERE (freed_ms IS NOT NULL AND taken_ms < ?1)
                OR (freed_ms IS NOT NULL AND taken_ms < ?2
                    AND (ticket IS NULL
                         OR (ticket IN (SELECT ticket_id FROM events
                                        WHERE name = 'merge.done' AND at < ?3)
                             AND ticket NOT IN (SELECT ticket_id FROM events
                                                WHERE name = 'merge.done' AND at >= ?3))))",
            params![
                now - BUILD_KEEP_ALL_DAYS * DAY_MS,
                now - BUILD_KEEP_DAYS * DAY_MS,
                since
            ],
        )?;
        Ok(())
    }

    /// The guard of the slot `key` holds claimed it: the command runs, so
    /// the hold is a build that ran.
    pub(super) fn note_build_claimed(&self, key: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE builds SET claimed_ms = COALESCE(claimed_ms, ?2)
             WHERE id = (SELECT MAX(id) FROM builds WHERE key = ?1)",
            params![key, self.now().0],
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
    pub(crate) fn note_build_wait(&self, key: &str, waited_ms: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE builds SET waited_ms = ?2
             WHERE id = (SELECT MAX(id) FROM builds WHERE key = ?1)",
            params![key, waited_ms],
        )?;
        Ok(())
    }

    /// Keep what the latest build under `key` measured; a field not measured
    /// leaves what is kept.
    pub(crate) fn note_build_measure(
        &self,
        key: &str,
        measure: &BuildMeasure,
    ) -> Result<(), StoreError> {
        if *measure == BuildMeasure::default() {
            return Ok(());
        }
        self.conn.execute(
            "UPDATE builds SET peak_mem_mb = COALESCE(?2, peak_mem_mb),
                    rerun_peak_mem_mb = COALESCE(?3, rerun_peak_mem_mb),
                    base_peak_mem_mb = COALESCE(?4, base_peak_mem_mb),
                    run_ms = COALESCE(?5, run_ms), base_ms = COALESCE(?6, base_ms),
                    test_peak_mem_mb = COALESCE(?7, test_peak_mem_mb),
                    test_disk_mb = COALESCE(?8, test_disk_mb)
             WHERE id = (SELECT MAX(id) FROM builds WHERE key = ?1)",
            params![
                key,
                measure.peak_mem_mb,
                measure.rerun_peak_mem_mb,
                measure.base_peak_mem_mb,
                measure.run_ms,
                measure.base_ms,
                measure.test_peak_mem_mb,
                measure.test_disk_mb
            ],
        )?;
        Ok(())
    }

    /// `host`'s builds cap in effect is `cap` now. Kept only when it differs
    /// from the cap last kept, so each row is a change. Rows past the keep
    /// are forgotten, but the last of them stays: it is the cap in effect
    /// where the window begins.
    pub fn note_build_cap(&self, host: &str, cap: u32) -> Result<(), StoreError> {
        let now = self.now().0;
        let latest: Option<u32> = self
            .conn
            .query_row(
                "SELECT cap FROM build_caps WHERE host = ?1 ORDER BY id DESC LIMIT 1",
                [host],
                |row| row.get(0),
            )
            .optional()?;
        if latest == Some(cap) {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO build_caps (host, cap, at_ms) VALUES (?1, ?2, ?3)",
            params![host, cap, now],
        )?;
        self.conn.execute(
            "DELETE FROM build_caps WHERE host = ?1 AND at_ms < ?2
                AND id < (SELECT MAX(id) FROM build_caps WHERE host = ?1 AND at_ms < ?2)",
            params![host, now - BUILD_KEEP_ALL_DAYS * DAY_MS],
        )?;
        Ok(())
    }

    /// The stretches of the window `[since, now]` in which `host`'s cap was
    /// one value: `(start, end, cap)`. Before the first change in the window
    /// the cap is the one in effect at its start, else the first change's,
    /// else `cap_now`; with none of them no stretch has a cap.
    fn cap_stretches(
        &self,
        host: &str,
        since: i64,
        now: i64,
        cap_now: Option<u32>,
    ) -> Result<Vec<(i64, i64, u32)>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT at_ms, cap FROM build_caps WHERE host = ?1 ORDER BY id")?;
        let changes: Vec<(i64, u32)> = statement
            .query_map([host], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let before = changes.iter().rev().find(|(at, _)| *at <= since);
        let inside: Vec<&(i64, u32)> = changes
            .iter()
            .filter(|(at, _)| *at > since && *at <= now)
            .collect();
        let Some(first) = before
            .map(|(_, cap)| *cap)
            .or(inside.first().map(|(_, cap)| *cap))
            .or(cap_now)
        else {
            return Ok(Vec::new());
        };
        let mut stretches = Vec::new();
        let (mut start, mut cap) = (since, first);
        for (at, next) in inside {
            stretches.push((start, *at, cap));
            (start, cap) = (*at, *next);
        }
        stretches.push((start, now, cap));
        Ok(stretches)
    }

    /// Each repo and host with a build that held its slot in the
    /// [`BUILD_DAYS`] to now, by repo then host. `caps_now` is each host's
    /// builds cap now, for a host with no change of cap kept yet.
    pub fn repo_host_builds(
        &self,
        caps_now: &BTreeMap<String, u32>,
    ) -> Result<Vec<RepoHostBuilds>, StoreError> {
        let now = self.now().0;
        let since = now - BUILD_DAYS * DAY_MS;
        // Checks for tickets merged in the window include checks before it.
        let mut counts = self.conn.prepare(MERGED_CHECK_COUNTS)?;
        let mut per_group: BTreeMap<(String, String), Vec<i64>> = BTreeMap::new();
        for count in counts.query_map([since], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })? {
            let (repo, host, count) = count?;
            per_group.entry((repo, host)).or_default().push(count);
        }
        let mut statement = self.conn.prepare(WINDOW_BUILDS)?;
        let rows = statement.query_map(params![now, since], |row| {
            Ok(Row {
                repo: row.get(0)?,
                host: row.get(1)?,
                check: row.get::<_, String>(2)? == "check",
                waited_ms: row.get(3)?,
                taken_ms: row.get(4)?,
                freed_ms: row.get(5)?,
                run_ms: row.get(6)?,
                base_ms: row.get(7)?,
                peaks: [row.get(8)?, row.get(9)?, row.get(10)?],
                claimed: row.get::<_, Option<i64>>(11)?.is_some(),
                test_peak: row.get(12)?,
                test_disk: row.get(13)?,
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
        let in_window =
            |row: &&Row| row.taken_ms <= now && row.freed_ms.is_none_or(|freed| freed >= since);
        // Each host's stretches of one cap, and the slot time every repo's
        // builds held in each: a stretch counts no more than its cap allows.
        let mut stretches: BTreeMap<String, Vec<(i64, i64, u32)>> = BTreeMap::new();
        for (_, host) in groups.keys() {
            if !stretches.contains_key(host) {
                let host_stretches =
                    self.cap_stretches(host, since, now, caps_now.get(host).copied())?;
                stretches.insert(host.clone(), host_stretches);
            }
        }
        let held_in = |rows: &[Row], from: i64, to: i64| -> i64 {
            rows.iter()
                .map(|row| (row.freed_ms.unwrap_or(now).min(to) - row.taken_ms.max(from)).max(0))
                .sum()
        };
        // Every repo's slot time in each of a host's stretches.
        let mut host_held: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
        for ((_, host), rows) in &groups {
            let held = host_held
                .entry(host)
                .or_insert_with(|| vec![0; stretches[host].len()]);
            for (total, &(from, to, _)) in held.iter_mut().zip(&stretches[host]) {
                *total += held_in(rows, from, to);
            }
        }
        let host_held: BTreeMap<String, Vec<i64>> = host_held
            .into_iter()
            .map(|(host, held)| (host.to_string(), held))
            .collect();
        let mut out = Vec::new();
        for ((repo, host), rows) in groups {
            let per_ticket = per_group
                .remove(&(repo.clone(), host.clone()))
                .unwrap_or_default();
            let within: Vec<&Row> = rows.iter().filter(in_window).collect();
            if within.is_empty() {
                continue;
            }
            let held = |row: &&Row| row.freed_ms.unwrap_or(now).min(now) - row.taken_ms.max(since);
            let checks = || within.iter().filter(|row| row.check);
            // A slot run counts once its guard claimed the slot: one given
            // back unclaimed ran nothing, though it held the slot.
            let jobs: Vec<&&Row> = within
                .iter()
                .filter(|row| !row.check && row.claimed)
                .collect();
            let mut open_ms = 0;
            let mut busy_ms = 0.0;
            for (&(from, to, cap), &all) in stretches[&host].iter().zip(&host_held[&host]) {
                let room = i64::from(cap) * (to - from);
                open_ms += room;
                // Held time past what the cap allowed is not counted: the
                // host's repos share the room by what each held.
                let own = held_in(&rows, from, to) as f64;
                busy_ms += if all > room {
                    own * room as f64 / all as f64
                } else {
                    own
                };
            }
            out.push(RepoHostBuilds {
                repo,
                host,
                checks_per_ticket: mean_p90(per_ticket),
                check_ms: median_p90(checks().filter_map(|row| row.run_ms).collect()),
                base_ms: median_p90(checks().filter_map(|row| row.base_ms).collect()),
                held_ms: within.iter().map(held).map(|ms| ms.max(0)).sum(),
                busy_ms: busy_ms.round() as i64,
                open_ms,
                wait_ms: median_p90(checks().filter_map(|row| row.waited_ms).collect()),
                // Each run in a build's slot is a build of its own: a check
                // that failed and ran again, and its base run, are three.
                peak_mem_mb: median_most(
                    within.iter().flat_map(|row| row.peaks).flatten().collect(),
                ),
                test_peak_mem_mb: median_most(checks().filter_map(|row| row.test_peak).collect()),
                test_disk_mb: median_most(checks().filter_map(|row| row.test_disk).collect()),
                job_builds: u32::try_from(jobs.len()).unwrap_or(u32::MAX),
                job_slot_ms: jobs.iter().map(|row| held(row).max(0)).sum(),
                cache_suspect: 0,
                worktree_build_mb: None,
            });
        }
        // The two measures of a model job's end (t-728) join the repo and
        // host they name, which may have held no slot in the window.
        let mut suspects = self.cache_suspects()?;
        let mut worktrees = self.worktree_builds(since)?;
        for entry in &mut out {
            let key = (entry.repo.clone(), entry.host.clone());
            entry.cache_suspect = suspects.remove(&key).unwrap_or(0);
            entry.worktree_build_mb = worktrees.remove(&key).and_then(median_most);
        }
        let rest: std::collections::BTreeSet<(String, String)> =
            suspects.keys().chain(worktrees.keys()).cloned().collect();
        for (repo, host) in rest {
            let key = (repo, host);
            out.push(RepoHostBuilds {
                cache_suspect: suspects.remove(&key).unwrap_or(0),
                worktree_build_mb: worktrees.remove(&key).and_then(median_most),
                ..RepoHostBuilds::empty(key.0, key.1)
            });
        }
        out.sort_by(|a, b| (&a.repo, &a.host).cmp(&(&b.repo, &b.host)));
        Ok(out)
    }

    /// The worktree build output each model job measured at its end, in MB,
    /// for jobs that ended since `since`, per repo and host.
    fn worktree_builds(
        &self,
        since: i64,
    ) -> Result<BTreeMap<(String, String), Vec<i64>>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT t.repo, r.host, j.worktree_build_mb
             FROM jobs j JOIN runs r ON r.id = j.run_id JOIN tickets t ON t.id = r.ticket_id
             WHERE j.worktree_build_mb IS NOT NULL AND j.ended_at >= ?1",
        )?;
        let rows = statement.query_map([since], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut out: BTreeMap<(String, String), Vec<i64>> = BTreeMap::new();
        for row in rows {
            let (repo, host, mb) = row?;
            out.entry((repo, host)).or_default().push(mb);
        }
        Ok(out)
    }
}

struct Row {
    repo: String,
    host: String,
    check: bool,
    waited_ms: Option<i64>,
    taken_ms: i64,
    freed_ms: Option<i64>,
    run_ms: Option<i64>,
    base_ms: Option<i64>,
    /// The peak memory of the build's check run, its rerun and its base run.
    peaks: [Option<i64>; 3],
    /// Whether its guard claimed the slot: a `yard slot run` that ran.
    claimed: bool,
    /// The peak memory and checkout size of the build's test slot.
    test_peak: Option<i64>,
    test_disk: Option<i64>,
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
