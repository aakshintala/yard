//! The `yard/ci` verdicts yardd posted (`docs/design/ci-throughput.md`,
//! section 1): the merged tickets whose verdict forgave main's failures, the
//! `verdict.masked` record with its alert, and measures 1, 2 and 4 of
//! section 7.
//!
//! Holds: `VERDICT_POSTED`, `VERDICT_MASKED`; what merged verdicts forgave,
//! `record_masked` (its alert to the coordinator), and `verdict_measures`,
//! measures 1, 2 and 4 of ci-throughput.md section 7.
//!
//! Edit it for: Queries over verdicts.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::params;
use serde_json::{Value, json};

use super::{NewPost, PostKind, Store, StoreError, YARDD};
use crate::types::{TicketId, Timestamp};

/// On a ticket's record: yardd posted `yard/ci` on its head, under the claim
/// (ci-throughput.md section 1). `head`; `state` (`success`, `failure` or
/// `pending`); `description`; `forgiven` and `new` (tests by full identity,
/// `workflow/job: binary test`); `main_commit` (main's decided head whose
/// failing tests were read; null when none was); and what it was decided from:
/// `runs` (each `[run, attempt]`), `failures`, `failed_in` (their tests by
/// run, each `[run, attempt, tests]`), `main_failing`, `main_red`
/// (main's decided head had a run that did not succeed, whatever failed; null
/// when main was not read), `runner_seconds`. A pass posts only when the state,
/// description or runs differ from the last on that head.
pub const VERDICT_POSTED: &str = "verdict.posted";
/// On a merged ticket's record: a test its verdict forgave still fails on
/// main's decided head after a merged `fixes_main` ticket that named it.
/// `{test, pr, why}`. Appended, unheld, on the forgiving ticket, once per test,
/// with an `alert` post to the coordinator in the same transaction.
pub const VERDICT_MASKED: &str = "verdict.masked";
/// Who a masked failure alerts.
const COORDINATOR: &str = "coordinator";

/// A merged ticket whose last verdict before the merge forgave tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forgave {
    pub ticket: TicketId,
    pub pr: i64,
    /// Each forgiven test by its full identity, as the verdict named it.
    pub tests: Vec<String>,
    /// Those already recorded `verdict.masked`.
    pub masked: BTreeSet<String>,
}

/// Measures 1, 2 and 4 of section 7 over one window of the record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VerdictMeasures {
    /// 1: decided heads that had a failure while main was red (the verdict
    /// read main's list at a commit).
    pub failed_while_red: u32,
    /// 1: of those, the ones whose every failure main had.
    pub forgiven_only: u32,
    /// 1: of those, the ones with a failed build, clippy, fmt or other
    /// non-test job, or a test job with no usable report.
    pub other_job: u32,
    /// 1: decided heads that had a failure while main was green.
    pub failed_while_green: u32,
    /// 1: of those, the ones with a non-test failure.
    pub other_job_green: u32,
    /// 2: tickets merged in the window.
    pub merged: u32,
    /// 2: distinct Actions runs the merged tickets' verdicts read.
    pub runs: u32,
    /// 2: the runners' time those runs took, in seconds, from their jobs.
    pub runner_seconds: u64,
    /// 4: forgiven failures on the merged tickets' last verdicts.
    pub forgiven: u32,
    /// 4: `verdict.masked` records in the window.
    pub masked: u32,
}

impl VerdictMeasures {
    /// Measure 2's runner-hours.
    pub fn runner_hours(&self) -> f64 {
        self.runner_seconds as f64 / 3600.0
    }

    /// Measure 2's runner-hours per merged ticket.
    pub fn runner_hours_per_ticket(&self) -> f64 {
        match self.merged {
            0 => 0.0,
            merged => self.runner_hours() / f64::from(merged),
        }
    }
}

impl Store {
    /// Every merged ticket of `repo` whose last verdict before its merge
    /// forgave a test, with the tests already recorded masked.
    pub fn verdicts_forgiven(&self, repo: &str) -> Result<Vec<Forgave>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT t.id, json_extract(m.payload, '$.pr'), v.payload
             FROM tickets t
             JOIN events m ON m.ticket_id = t.id AND m.name = 'merge.done'
             JOIN events v ON v.ticket_id = t.id AND v.name = ?1
             WHERE t.repo = ?2
               AND v.seq = (SELECT MAX(seq) FROM events
                            WHERE ticket_id = t.id AND name = ?1 AND seq < m.seq)
             ORDER BY t.id",
        )?;
        let rows = statement
            .query_map(params![VERDICT_POSTED, repo], |row| {
                Ok((
                    TicketId(row.get(0)?),
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut found = Vec::new();
        for (ticket, pr, payload) in rows {
            let payload: Value = serde_json::from_str(&payload)?;
            if payload["state"] != "success" {
                continue;
            }
            let tests = names(&payload["forgiven"]);
            if tests.is_empty() {
                continue;
            }
            let masked = self
                .events(ticket)?
                .into_iter()
                .filter(|event| event.name == VERDICT_MASKED)
                .filter_map(|event| event.payload["test"].as_str().map(str::to_string))
                .collect();
            found.push(Forgave {
                ticket,
                pr: pr.unwrap_or_default(),
                tests,
                masked,
            });
        }
        Ok(found)
    }

    /// The commit each merged ticket of `repo` made on main, by ticket.
    pub fn merge_commits(&self, repo: &str) -> Result<BTreeMap<TicketId, String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT t.id, json_extract(e.payload, '$.commit')
             FROM events e JOIN tickets t ON t.id = e.ticket_id
             WHERE e.name = 'merge.done' AND t.repo = ?1 ORDER BY e.seq",
        )?;
        let rows = statement
            .query_map(params![repo], |row| {
                Ok((TicketId(row.get(0)?), row.get::<_, Option<String>>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(ticket, commit)| Some((ticket, commit?)))
            .collect())
    }

    /// Record that `test`, forgiven on `ticket`'s PR `pr`, still fails on main
    /// after the fix of main's break merged, and alert the coordinator, in one
    /// transaction (section 7, measure 4).
    pub fn record_masked(
        &self,
        ticket: TicketId,
        pr: i64,
        test: &str,
        why: &str,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            self.append_event(ticket, VERDICT_MASKED, &json!({ "test": test, "pr": pr }))?;
            self.new_post(&NewPost {
                sender: YARDD.to_string(),
                addressee: Some(COORDINATOR.to_string()),
                kind: PostKind::Alert,
                ticket: Some(ticket),
                reply_to: None,
                body: format!(
                    "{ticket}'s verdict forgave {test} on PR #{pr}, and it still fails on main \
                     after {why}: the PR may have broken it in a new way. Set the repo's \
                     `ci_verdict` to \"strict\" if this passes your bar."
                ),
            })?;
            Ok(())
        })
    }

    /// Measures 1, 2 and 4 of section 7 for `repo`, from `since` up to, not
    /// including, `until`.
    pub fn verdict_measures(
        &self,
        repo: &str,
        since: Timestamp,
        until: Timestamp,
    ) -> Result<VerdictMeasures, StoreError> {
        let mut measures = VerdictMeasures::default();
        let in_window = |name: &str| -> Result<Vec<(TicketId, i64, Value)>, StoreError> {
            let mut statement = self.conn.prepare(
                "SELECT e.ticket_id, e.seq, e.payload
                 FROM events e JOIN tickets t ON t.id = e.ticket_id
                 WHERE e.name = ?1 AND t.repo = ?2 AND e.at >= ?3 AND e.at < ?4
                 ORDER BY e.seq",
            )?;
            let rows = statement
                .query_map(params![name, repo, since.0, until.0], |row| {
                    Ok((
                        TicketId(row.get(0)?),
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            rows.into_iter()
                .map(|(ticket, seq, payload)| Ok((ticket, seq, serde_json::from_str(&payload)?)))
                .collect()
        };
        // Measure 1: once per head, its last decided verdict in the window.
        let mut heads: BTreeMap<String, Value> = BTreeMap::new();
        for (_, _, payload) in in_window(VERDICT_POSTED)? {
            if payload["state"] == "pending" {
                continue;
            }
            if let Some(head) = payload["head"].as_str() {
                heads.insert(head.to_string(), payload);
            }
        }
        for payload in heads.values() {
            let nonempty = |value: &Value| !value.as_array().is_none_or(Vec::is_empty);
            let other = nonempty(&payload["failures"]["other"]);
            let failed = nonempty(&payload["failures"]["tests"]) || other;
            // Only a verdict that read main's decided head says which it was.
            if !failed || payload["main_commit"].is_null() {
                continue;
            }
            // `main_red` is main's decided head, whatever failed on it; an
            // older record without it falls back to main's failed tests.
            let red = payload["main_red"]
                .as_bool()
                .unwrap_or_else(|| nonempty(&payload["main_failing"]));
            if red {
                measures.failed_while_red += 1;
                if other {
                    measures.other_job += 1;
                } else if payload["state"] == "success" {
                    measures.forgiven_only += 1;
                }
            } else {
                measures.failed_while_green += 1;
                if other {
                    measures.other_job_green += 1;
                }
            }
        }
        // Measures 2 and 4: the tickets merged in the window.
        for (ticket, merged_at, _) in in_window("merge.done")? {
            measures.merged += 1;
            let events = self.events(ticket)?;
            let mut runs = BTreeSet::new();
            let mut seconds: BTreeMap<(i64, u32), u64> = BTreeMap::new();
            let mut last = None;
            for event in events.iter().filter(|event| event.seq < merged_at) {
                if event.name != VERDICT_POSTED {
                    continue;
                }
                for run in event.payload["runs"].as_array().into_iter().flatten() {
                    runs.insert(run.to_string());
                }
                for entry in event.payload["runner_seconds"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    if let (Some(run), Some(attempt), Some(took)) =
                        (entry[0].as_i64(), entry[1].as_u64(), entry[2].as_u64())
                    {
                        seconds.insert((run, attempt as u32), took);
                    }
                }
                last = Some(&event.payload);
            }
            measures.runs += runs.len() as u32;
            measures.runner_seconds += seconds.values().sum::<u64>();
            if let Some(last) = last
                && last["state"] == "success"
            {
                measures.forgiven += names(&last["forgiven"]).len() as u32;
            }
        }
        measures.masked = in_window(VERDICT_MASKED)?.len() as u32;
        Ok(measures)
    }
}

fn names(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
#[path = "verdicts/tests.rs"]
mod tests;
