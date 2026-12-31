//! The `yard/ci` verdicts yardd posted (`docs/design/ci-throughput.md`,
//! section 1): the merged tickets whose verdict forgave main's failures and
//! the `verdict.masked` record with its alert.
//!
//! Holds: `VERDICT_POSTED`, `VERDICT_MASKED`; what merged verdicts forgave,
//! `record_masked` (its alert to the coordinator).
//!
//! Edit it for: Queries over verdicts.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::params;
use serde_json::{Value, json};

use super::{NewPost, PostKind, Store, StoreError, YARDD};
use crate::values::ids::TicketId;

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
pub(crate) const VERDICT_POSTED: &str = "verdict.posted";
/// On a merged ticket's record: a test its verdict forgave still fails on
/// main's decided head after a merged `fixes_main` ticket that named it.
/// `{test, pr, why}`. Appended, unheld, on the forgiving ticket, once per test,
/// with an `alert` post to the coordinator in the same transaction.
pub(crate) const VERDICT_MASKED: &str = "verdict.masked";
/// Who a masked failure alerts.
const COORDINATOR: &str = "coordinator";

/// A merged ticket whose last verdict before the merge forgave tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Forgave {
    pub(crate) ticket: TicketId,
    pub(crate) pr: i64,
    /// Each forgiven test by its full identity, as the verdict named it.
    pub(crate) tests: Vec<String>,
    /// Those already recorded `verdict.masked`.
    pub(crate) masked: BTreeSet<String>,
}

impl Store {
    /// Every merged ticket of `repo` whose last verdict before its merge
    /// forgave a test, with the tests already recorded masked.
    pub(crate) fn verdicts_forgiven(&self, repo: &str) -> Result<Vec<Forgave>, StoreError> {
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
    pub(crate) fn merge_commits(
        &self,
        repo: &str,
    ) -> Result<BTreeMap<TicketId, String>, StoreError> {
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
    pub(crate) fn record_masked(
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
