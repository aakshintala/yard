//! The fix-round figures of `GET /api/rounds` (`docs/design/review-rounds.md`,
//! section 1e): over the tickets that merged in a window, how many fix
//! rounds each took and what caused them.

use rusqlite::params;

use super::{Cause, Store, StoreError};
use crate::types::Timestamp;

/// Fix rounds over a window. A fix round is a `fix.done`, as the position
/// fold counts them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RoundsReport {
    /// Tickets whose `merge.done` is in the window.
    pub tickets: u32,
    /// Tickets by fix-round count: 0, 1, 2, 3, 4 or more.
    pub per_ticket: [u32; 5],
    /// Every fix round of those tickets, one that was sent no findings (a CI
    /// fix) included: the denominator of a cause's share.
    pub fix_rounds: u32,
    /// Rounds by cause: a round sent `n` findings gives 1/`n` to each one's
    /// cause. A round sent none (a CI fix) gives nothing.
    pub by_cause: Vec<(Cause, f64)>,
}

impl Store {
    pub fn rounds_report(&self, since: Timestamp) -> Result<RoundsReport, StoreError> {
        let mut report = RoundsReport::default();
        let mut tickets = self.conn.prepare(
            "SELECT DISTINCT ticket_id FROM events WHERE name = 'merge.done' AND at >= ?1",
        )?;
        let mut fixes = self
            .conn
            .prepare("SELECT payload FROM events WHERE ticket_id = ?1 AND name = 'fix.done'")?;
        let mut cause = self
            .conn
            .prepare("SELECT cause FROM findings WHERE id = ?1")?;
        let merged: Vec<i64> = tickets
            .query_map(params![since.0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for ticket in merged {
            let payloads: Vec<String> = fixes
                .query_map(params![ticket], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            report.tickets += 1;
            report.per_ticket[payloads.len().min(4)] += 1;
            report.fix_rounds += payloads.len() as u32;
            for payload in payloads {
                let payload: serde_json::Value = serde_json::from_str(&payload)?;
                let ids: Vec<i64> = payload["findings"]
                    .as_array()
                    .map(|ids| ids.iter().filter_map(|id| id.as_i64()).collect())
                    .unwrap_or_default();
                for id in &ids {
                    let word: Option<String> = cause
                        .query_row(params![id], |row| row.get(0))
                        .unwrap_or(None);
                    // NULL, or a finding gone, reads as `implementation`.
                    let cause = word
                        .and_then(|word| serde_json::from_value(word.into()).ok())
                        .unwrap_or_default();
                    let share = 1.0 / ids.len() as f64;
                    match report.by_cause.iter_mut().find(|(seen, _)| *seen == cause) {
                        Some((_, rounds)) => *rounds += share,
                        None => report.by_cause.push((cause, share)),
                    }
                }
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::ports::job_runner::JobKind;
    use crate::store::testing::{store, ticket};
    use crate::store::{Held, ReviewKind};
    use crate::types::CommitSha;
    use std::time::Duration;

    fn rounds_of(report: &RoundsReport, cause: Cause) -> f64 {
        report
            .by_cause
            .iter()
            .find(|(seen, _)| *seen == cause)
            .map_or(0.0, |(_, rounds)| *rounds)
    }

    #[test]
    fn a_report_buckets_merged_tickets_by_fix_rounds_and_splits_a_round_across_its_findings() {
        let (store, _) = store();
        let ids: Vec<_> = (0..3)
            .map(|n| ticket(&store, &format!("t{n}"), &[]).id)
            .collect();
        let held = Held {
            ticket: ids[1],
            holder: "lane-a",
            lease: Duration::from_secs(60),
        };
        store.claim(ids[1], "lane-a", held.lease).unwrap();
        let run = store.start_run(ids[1], "host").unwrap();
        let job = store.new_job(run, ids[1], JobKind::Review).unwrap().id;
        let bodies = [
            ("a".to_string(), Cause::Implementation),
            ("b".to_string(), Cause::Implementation),
            ("c".to_string(), Cause::TestGap),
        ];
        let (_, findings) = store
            .record_review(
                held,
                ReviewKind::Code,
                &CommitSha("c1".to_string()),
                job,
                &bodies,
                |review, found| {
                    Ok((
                        "review.done".to_string(),
                        json!({"review": review, "findings": found}),
                    ))
                },
            )
            .unwrap();
        store
            .append_event(ids[1], "fix.done", &json!({"findings": findings}))
            .unwrap();
        // A CI fix sent no findings and still is a round.
        for _ in 0..6 {
            store.append_event(ids[2], "fix.done", &json!({})).unwrap();
        }
        // A ticket that has not merged is not counted.
        let open = ticket(&store, "open", &[]).id;
        store.append_event(open, "fix.done", &json!({})).unwrap();
        for id in &ids {
            store.append_event(*id, "merge.done", &json!({})).unwrap();
        }
        let report = store.rounds_report(Timestamp(0)).unwrap();
        assert_eq!(report.tickets, 3);
        assert_eq!(report.per_ticket, [1, 1, 0, 0, 1]);
        assert_eq!(report.fix_rounds, 7);
        assert!((rounds_of(&report, Cause::Implementation) - 2.0 / 3.0).abs() < 1e-9);
        assert!((rounds_of(&report, Cause::TestGap) - 1.0 / 3.0).abs() < 1e-9);
    }
}
