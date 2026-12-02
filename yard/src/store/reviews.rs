//! Reviews and their findings.

use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::{Store, StoreError, parsed, text};
use crate::types::{CommitSha, FindingId, JobId, ReviewId, TicketId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewKind {
    /// The Standards and Spec review.
    Code,
    Behaviour,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingState {
    Open,
    /// Fixed, or refuted with evidence a verify accepted.
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub id: FindingId,
    pub review: ReviewId,
    pub body: String,
    pub state: FindingState,
}

impl Store {
    /// Record a review of `commit` and one open finding per entry of
    /// `findings`. A review with no findings approves.
    pub fn record_review(
        &self,
        ticket: TicketId,
        kind: ReviewKind,
        commit: &CommitSha,
        job: JobId,
        findings: &[String],
    ) -> Result<(ReviewId, Vec<FindingId>), StoreError> {
        let open = text(&FindingState::Open)?;
        let tx = self.transaction()?;
        let review: i64 = tx.query_row(
            "INSERT INTO reviews (ticket_id, kind, commit_id, job_id, at)
             VALUES (?1, ?2, ?3, ?4, ?5) RETURNING id",
            params![ticket.0, text(&kind)?, commit.0, job.0, self.now().0],
            |row| row.get(0),
        )?;
        let mut ids = Vec::with_capacity(findings.len());
        for body in findings {
            let id = tx.query_row(
                "INSERT INTO findings (review_id, body, state) VALUES (?1, ?2, ?3) RETURNING id",
                params![review, body, open],
                |row| row.get(0),
            )?;
            ids.push(FindingId(id));
        }
        tx.commit()?;
        Ok((ReviewId(review), ids))
    }

    /// A ticket's open findings, oldest first.
    pub fn open_findings(&self, ticket: TicketId) -> Result<Vec<Finding>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT findings.id, review_id, body, state
             FROM findings JOIN reviews ON reviews.id = findings.review_id
             WHERE reviews.ticket_id = ?1 AND state = ?2 ORDER BY findings.id",
        )?;
        let findings = statement
            .query_map(params![ticket.0, text(&FindingState::Open)?], |row| {
                Ok(Finding {
                    id: FindingId(row.get(0)?),
                    review: ReviewId(row.get(1)?),
                    body: row.get(2)?,
                    state: parsed(row, 3)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(findings)
    }

    pub fn close_finding(&self, finding: FindingId) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE findings SET state = ?2 WHERE id = ?1",
            params![finding.0, text(&FindingState::Closed)?],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::job_runner::JobKind;
    use crate::store::testing::{store, ticket};

    #[test]
    fn findings_stay_open_until_closed() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let other = ticket(&store, "other", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.start_job(run, JobKind::Review, "job-1").unwrap();
        let commit = CommitSha("c1".to_string());
        let bodies = ["off by one".to_string(), "missing test".to_string()];

        let (review, findings) = store
            .record_review(id, ReviewKind::Code, &commit, job, &bodies)
            .unwrap();
        let (_, none) = store
            .record_review(other, ReviewKind::Behaviour, &commit, job, &[])
            .unwrap();

        assert_eq!(none, Vec::new());
        assert_eq!(findings.len(), 2);
        assert_eq!(store.open_findings(other).unwrap(), Vec::new());

        store.close_finding(findings[0]).unwrap();
        assert_eq!(
            store.open_findings(id).unwrap(),
            vec![Finding {
                id: findings[1],
                review,
                body: "missing test".to_string(),
                state: FindingState::Open,
            }]
        );
    }
}
