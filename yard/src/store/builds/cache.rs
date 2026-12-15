//! Local passes that looked like a stale cache (repos.md section 6,
//! `cache_suspect`; t-728, D-728-1): a local pass of the whole check on a
//! commit whose CI then failed a test with no flake record.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use super::{BUILD_DAYS, DAY_MS};
use crate::store::{Store, StoreError};
use crate::types::TicketId;

/// The event that records one suspect pass: `commit`, `job` (the check job
/// whose pass is suspect), `host` (the host that ran it) and `tests` (the
/// CI failures no flake record named when it was written).
pub const CACHE_SUSPECT: &str = "cache.suspect";

impl Store {
    /// CI failed `failed` on `commit` of `ticket` for good: no rerun is left
    /// to pass it. When a local check passed that commit, and some failed
    /// test has no `flake.seen` naming it, append `cache.suspect`, once per
    /// commit, and say so. The failed tests are those the commit's
    /// `wait_ci.rerun` read from the logs, else `failed`, the failed checks'
    /// names. The host is the one whose check passed the commit, else
    /// `fallback_host`.
    pub fn note_ci_failed(
        &self,
        ticket: TicketId,
        commit: &str,
        failed: &[String],
        fallback_host: &str,
    ) -> Result<bool, StoreError> {
        let tx = self.join()?;
        let suspect = self.suspect_pass(ticket, commit, failed, fallback_host)?;
        if let Some(payload) = &suspect {
            self.append_event(ticket, CACHE_SUSPECT, payload)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(suspect.is_some())
    }

    fn suspect_pass(
        &self,
        ticket: TicketId,
        commit: &str,
        failed: &[String],
        fallback_host: &str,
    ) -> Result<Option<Value>, StoreError> {
        let named = |name: &str| -> Result<Vec<Value>, StoreError> {
            let mut statement = self.conn.prepare(
                "SELECT payload FROM events WHERE ticket_id = ?1 AND name = ?2
                   AND json_extract(payload, '$.commit') = ?3 ORDER BY seq",
            )?;
            let payloads = statement
                .query_map(params![ticket.0, name, commit], |row| {
                    row.get::<_, String>(0)
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(payloads
                .iter()
                .filter_map(|payload| serde_json::from_str(payload).ok())
                .collect())
        };
        if !named(CACHE_SUSPECT)?.is_empty() {
            return Ok(None);
        }
        let Some(pass) = named("check.done")?.into_iter().last() else {
            return Ok(None);
        };
        // A pass the receipt gave ran no check: the earlier job whose receipt
        // matched is the one that passed the commit.
        let Some(job) = pass
            .get("receipt")
            .and_then(Value::as_i64)
            .or_else(|| pass.get("job").and_then(Value::as_i64))
        else {
            return Ok(None);
        };
        let mut tests: Vec<String> = named("wait_ci.rerun")?
            .iter()
            .filter_map(|rerun| rerun.get("tests").and_then(Value::as_array))
            .flatten()
            .filter_map(|test| test.as_str().map(str::to_string))
            .collect();
        if tests.is_empty() {
            tests = failed.to_vec();
        }
        tests.sort();
        tests.dedup();
        let mut unflaked = Vec::new();
        for test in tests {
            if !self.flake_recorded(&test)? {
                unflaked.push(test);
            }
        }
        if unflaked.is_empty() {
            return Ok(None);
        }
        let host: Option<String> = self
            .conn
            .query_row(
                "SELECT runs.host FROM jobs JOIN runs ON runs.id = jobs.run_id WHERE jobs.id = ?1",
                [job],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(Some(json!({
            "commit": commit,
            "job": job,
            "host": host.unwrap_or_else(|| fallback_host.to_string()),
            "tests": unflaked,
        })))
    }

    /// Whether some `flake.seen`, on any ticket, names `test`.
    fn flake_recorded(&self, test: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE name = 'flake.seen'
                              AND json_extract(payload, '$.test') = ?1)",
            [test],
            |row| row.get(0),
        )?)
    }

    /// `cache.suspect` events in the [`BUILD_DAYS`] to now, per repo and
    /// host. One whose every test has had a flake record since is not
    /// counted: the failure was a flake after all.
    pub(super) fn cache_suspects(&self) -> Result<BTreeMap<(String, String), u32>, StoreError> {
        let since = self.now().0 - BUILD_DAYS * DAY_MS;
        let mut statement = self.conn.prepare(
            "SELECT t.repo, json_extract(e.payload, '$.host'), json_extract(e.payload, '$.tests')
             FROM events e JOIN tickets t ON t.id = e.ticket_id
             WHERE e.name = ?1 AND e.at >= ?2",
        )?;
        let rows = statement
            .query_map(params![CACHE_SUSPECT, since], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut counts = BTreeMap::new();
        for (repo, host, tests) in rows {
            let Some(host) = host else { continue };
            let tests: Vec<String> = tests
                .and_then(|tests| serde_json::from_str(&tests).ok())
                .unwrap_or_default();
            let mut flaked = !tests.is_empty();
            for test in &tests {
                flaked &= self.flake_recorded(test)?;
            }
            if !flaked {
                *counts.entry((repo, host)).or_default() += 1;
            }
        }
        Ok(counts)
    }
}
