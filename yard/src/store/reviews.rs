//! Reviews and their findings.

use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Held, Store, StoreError, parsed, text};
use crate::types::{CommitSha, FindingId, JobId, ReviewId, TicketId};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewKind {
    /// The Standards and Spec review.
    #[default]
    Code,
    Behaviour,
    /// The findings a scoped verify added: new defects the fix diff itself
    /// introduced.
    Verify,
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
    /// Record a review of `commit`, one open finding per entry of `findings`,
    /// and the event `event` builds from their ids: one transaction under the
    /// claim, so the record never shows a review without its findings or
    /// findings without their review. A review with no findings approves.
    pub fn record_review(
        &self,
        held: Held<'_>,
        kind: ReviewKind,
        commit: &CommitSha,
        job: JobId,
        findings: &[String],
        event: impl FnOnce(ReviewId, &[FindingId]) -> Result<(String, Value), serde_json::Error>,
    ) -> Result<(ReviewId, Vec<FindingId>), StoreError> {
        let open = text(&FindingState::Open)?;
        let kind = text(&kind)?;
        self.while_held(held, || {
            let review: i64 = self.conn.query_row(
                "INSERT INTO reviews (ticket_id, kind, commit_id, job_id, at)
                 VALUES (?1, ?2, ?3, ?4, ?5) RETURNING id",
                params![held.ticket.0, kind, commit.0, job.0, self.now().0],
                |row| row.get(0),
            )?;
            let mut ids = Vec::with_capacity(findings.len());
            for body in findings {
                let id = self.conn.query_row(
                    "INSERT INTO findings (review_id, body, state) VALUES (?1, ?2, ?3)
                     RETURNING id",
                    params![review, body, open],
                    |row| row.get(0),
                )?;
                ids.push(FindingId(id));
            }
            let (name, payload) = event(ReviewId(review), &ids)?;
            self.append_event(held.ticket, &name, &payload)?;
            Ok((ReviewId(review), ids))
        })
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

    /// Record a verify of `commit`: close the findings in `closed`, add one
    /// open finding per entry of `new` (defects the fix diff introduced,
    /// under a `verify` review of the job), and append the event `event`
    /// builds from the new ids, as one transaction under the claim.
    #[allow(clippy::too_many_arguments)]
    pub fn record_verify(
        &self,
        held: Held<'_>,
        commit: &CommitSha,
        job: JobId,
        closed: &[FindingId],
        new: &[String],
        event: impl FnOnce(&[FindingId]) -> Result<(String, Value), serde_json::Error>,
    ) -> Result<Vec<FindingId>, StoreError> {
        let state = text(&FindingState::Closed)?;
        let open = text(&FindingState::Open)?;
        let kind = text(&ReviewKind::Verify)?;
        self.while_held(held, || {
            for finding in closed {
                self.conn.execute(
                    "UPDATE findings SET state = ?2 WHERE id = ?1",
                    params![finding.0, state],
                )?;
            }
            let mut ids = Vec::with_capacity(new.len());
            if !new.is_empty() {
                let review: i64 = self.conn.query_row(
                    "INSERT INTO reviews (ticket_id, kind, commit_id, job_id, at)
                     VALUES (?1, ?2, ?3, ?4, ?5) RETURNING id",
                    params![held.ticket.0, kind, commit.0, job.0, self.now().0],
                    |row| row.get(0),
                )?;
                for body in new {
                    let id = self.conn.query_row(
                        "INSERT INTO findings (review_id, body, state) VALUES (?1, ?2, ?3)
                         RETURNING id",
                        params![review, body, open],
                        |row| row.get(0),
                    )?;
                    ids.push(FindingId(id));
                }
            }
            let (name, payload) = event(&ids)?;
            self.append_event(held.ticket, &name, &payload)?;
            Ok(ids)
        })
    }

    /// Surveyor settles `UNDECIDED` findings held for it: close them and
    /// append the event, in one transaction. Surveyor does not hold the
    /// ticket's claim, so this is not fenced by it; the parked conductor
    /// picks the event up on its next pass. Fails, writing nothing, when a
    /// finding is not an open finding of the ticket.
    pub fn settle_findings(
        &self,
        ticket: TicketId,
        findings: &[FindingId],
        name: &str,
        payload: &Value,
    ) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        let open = self.open_findings(ticket)?;
        if let Some(stray) = findings
            .iter()
            .find(|id| !open.iter().any(|finding| finding.id == **id))
        {
            return Err(StoreError::NotOpen {
                ticket,
                finding: *stray,
            });
        }
        let closed = text(&FindingState::Closed)?;
        for finding in findings {
            self.conn.execute(
                "UPDATE findings SET state = ?2 WHERE id = ?1",
                params![finding.0, closed],
            )?;
        }
        self.append_event(ticket, name, payload)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::ports::job_runner::JobKind;
    use crate::store::testing::{store, ticket};

    const LEASE: Duration = Duration::from_secs(60);

    fn held(ticket: TicketId) -> Held<'static> {
        Held {
            ticket,
            holder: "lane-a",
            lease: LEASE,
        }
    }

    fn reviewed(review: ReviewId, findings: &[FindingId]) -> serde_json::Result<(String, Value)> {
        let payload = json!({"review": review, "findings": findings});
        Ok(("review.done".to_string(), payload))
    }

    #[test]
    fn findings_stay_open_until_a_verify_closes_them() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let other = ticket(&store, "other", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies = ["off by one".to_string(), "missing test".to_string()];
        store.claim(id, "lane-a", LEASE).unwrap();
        store.claim(other, "lane-a", LEASE).unwrap();

        let (review, findings) = store
            .record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed)
            .unwrap();
        let (_, none) = store
            .record_review(
                held(other),
                ReviewKind::Behaviour,
                &commit,
                job,
                &[],
                reviewed,
            )
            .unwrap();

        assert_eq!(none, Vec::new());
        assert_eq!(findings.len(), 2);
        assert_eq!(store.open_findings(other).unwrap(), Vec::new());

        // The review's event went in with it and carries the ids it made.
        let events = store.events(id).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].payload,
            json!({"review": review, "findings": findings})
        );

        let new = ["fix leaks a handle".to_string()];
        let added = store
            .record_verify(held(id), &commit, job, &findings[..1], &new, verified)
            .unwrap();
        let open = store.open_findings(id).unwrap();
        assert_eq!(
            open[0],
            Finding {
                id: findings[1],
                review,
                body: "missing test".to_string(),
                state: FindingState::Open,
            }
        );
        // The verify's new finding is open and its event carries the id.
        assert_eq!(open.len(), 2);
        assert_eq!(
            (open[1].id, open[1].body.as_str()),
            (added[0], "fix leaks a handle")
        );
        let events = store.events(id).unwrap();
        assert_eq!(events[1].payload, json!({"added": added}));

        // Surveyor settles the new one; a finding that is not open is refused
        // and nothing is written.
        let refused = store.settle_findings(id, &[findings[0]], "findings.settled", &json!({}));
        assert!(matches!(refused, Err(StoreError::NotOpen { .. })));
        store
            .settle_findings(id, &added, "findings.settled", &json!({}))
            .unwrap();
        assert_eq!(store.open_findings(id).unwrap().len(), 1);
        assert_eq!(store.events(id).unwrap().len(), 3);
    }

    fn verified(added: &[FindingId]) -> serde_json::Result<(String, Value)> {
        Ok(("verify.done".to_string(), json!({"added": added})))
    }

    #[test]
    fn a_review_or_verify_writes_all_of_itself_or_nothing() {
        let (store, clock) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies = ["off by one".to_string()];
        store.claim(id, "lane-a", LEASE).unwrap();

        // The event cannot be built: no review and no finding is left behind.
        let broken = |_: ReviewId, _: &[FindingId]| Err(serde::de::Error::custom("no event"));
        let result = store.record_review(held(id), ReviewKind::Code, &commit, job, &bodies, broken);
        assert!(matches!(result, Err(StoreError::Json(_))));
        assert_eq!(store.open_findings(id).unwrap(), Vec::new());

        let (_, findings) = store
            .record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed)
            .unwrap();

        // The claim is lost: neither call writes anything.
        clock.advance(LEASE);
        let review =
            store.record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed);
        assert!(matches!(review, Err(StoreError::ClaimLost { .. })));
        let new = ["new".to_string()];
        let verify = store.record_verify(held(id), &commit, job, &findings, &new, verified);
        assert!(matches!(verify, Err(StoreError::ClaimLost { .. })));
        assert_eq!(store.open_findings(id).unwrap().len(), 1);
        assert_eq!(store.events(id).unwrap().len(), 1);
    }
}
