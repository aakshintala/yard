//! Reviews and their findings.

use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Decision, DecisionKind, EventRow, Held, NewTicket, Store, StoreError, parsed, text};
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

/// What a scoped verify answered, as [`Store::record_verify`] records it.
#[derive(Debug, Clone, Copy)]
pub struct Verdict<'a> {
    pub commit: &'a CommitSha,
    pub job: JobId,
    /// The findings the verify was sent: those it leaves out of `open` close.
    pub sent: &'a [FindingId],
    pub open: &'a [FindingId],
    /// Of `open`, those held for surveyor.
    pub surveyor: &'a [FindingId],
    /// New P1 findings the fix diff itself introduced.
    pub new: &'a [String],
    /// Findings about behaviour this change did not introduce: each closes
    /// and gets a ticket of its own.
    pub preexisting: &'a [(FindingId, NewTicket)],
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

    /// The findings named by `ids` that belong to the ticket, open or closed,
    /// oldest first.
    pub fn findings_named(
        &self,
        ticket: TicketId,
        ids: &[FindingId],
    ) -> Result<Vec<Finding>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT findings.id, review_id, body, state
             FROM findings JOIN reviews ON reviews.id = findings.review_id
             WHERE reviews.ticket_id = ?1 ORDER BY findings.id",
        )?;
        let findings: Vec<Finding> = statement
            .query_map(params![ticket.0], |row| {
                Ok(Finding {
                    id: FindingId(row.get(0)?),
                    review: ReviewId(row.get(1)?),
                    body: row.get(2)?,
                    state: parsed(row, 3)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(findings
            .into_iter()
            .filter(|finding| ids.contains(&finding.id))
            .collect())
    }

    /// Record a verify of `commit` in one transaction under the claim.
    ///
    /// Settlement is final: a finding the store already shows closed (surveyor
    /// settled it while the verify ran) is dropped from `verdict`'s open,
    /// surveyor and pre-existing lists. Then: close every finding the verify
    /// was sent that it left out of `open`; add one open finding per entry of
    /// `new` (defects the fix diff introduced, under a `verify` review of the
    /// job); file one ticket per pre-existing finding, once across every
    /// record, appending `finding.filed`; and append the event `event` builds
    /// from the open ids (new ones last) and the surveyor ids.
    pub fn record_verify(
        &self,
        held: Held<'_>,
        verdict: Verdict<'_>,
        event: impl FnOnce(&[FindingId], &[FindingId]) -> Result<(String, Value), serde_json::Error>,
    ) -> Result<Vec<FindingId>, StoreError> {
        let state = text(&FindingState::Closed)?;
        let open = text(&FindingState::Open)?;
        let kind = text(&ReviewKind::Verify)?;
        let Verdict {
            commit,
            job,
            sent,
            new,
            preexisting,
            ..
        } = verdict;
        self.while_held(held, || {
            let still: Vec<FindingId> = self
                .open_findings(held.ticket)?
                .into_iter()
                .map(|finding| finding.id)
                .collect();
            let live = |ids: &[FindingId]| -> Vec<FindingId> {
                ids.iter()
                    .copied()
                    .filter(|id| still.contains(id))
                    .collect()
            };
            let mut kept = live(verdict.open);
            let surveyor = live(verdict.surveyor);
            for finding in sent.iter().filter(|id| !kept.contains(id)) {
                self.conn.execute(
                    "UPDATE findings SET state = ?2 WHERE id = ?1",
                    params![finding.0, state],
                )?;
            }
            let file: Vec<(i64, NewTicket)> = preexisting
                .iter()
                .filter(|(id, _)| still.contains(id) && !kept.contains(id))
                .map(|(id, ticket)| (id.0, ticket.clone()))
                .collect();
            self.file_each(held.ticket, "finding.filed", "finding", &file)?;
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
            kept.extend_from_slice(&ids);
            let (name, payload) = event(&kept, &surveyor)?;
            self.append_event(held.ticket, &name, &payload)?;
            Ok(ids)
        })
    }

    /// A role settles open findings, held for surveyor or not: close them
    /// and append the event, in one transaction. The role does not hold the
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
        self.settle(ticket, findings, name, payload)?;
        tx.commit()?;
        Ok(())
    }

    /// [`Store::settle_findings`], recording `ruling` as `by`'s decision
    /// in the same transaction, so the briefs' amendments carry it. Any open
    /// finding of the ticket may be settled. `stop` reads the ticket's record
    /// inside the transaction, before the settle, and whether an open finding
    /// is left after it; the row it returns, if any, is appended after
    /// `name`, so a stop the settle does not lift stays the last record. When
    /// a finding is not an open finding of the ticket, this fails with
    /// [`StoreError::NotOpen`] and writes nothing.
    pub fn settle_findings_with_ruling(
        &self,
        ticket: TicketId,
        findings: &[FindingId],
        stop: impl FnOnce(&[EventRow], bool) -> Result<Option<(String, Value)>, String>,
        ruling: &str,
        by: &str,
        (name, payload): &(String, Value),
    ) -> Result<Decision, StoreError> {
        let tx = self.transaction()?;
        let left = self
            .open_findings(ticket)?
            .iter()
            .any(|finding| !findings.contains(&finding.id));
        let kept = stop(&self.events(ticket)?, left)
            .map_err(|reason| StoreError::Refused { ticket, reason })?;
        self.settle(ticket, findings, name, payload)?;
        if let Some((name, payload)) = kept {
            self.append_event(ticket, &name, &payload)?;
        }
        let decision =
            self.insert_decision(ticket, DecisionKind::Role, ruling, None, Some(by), None)?;
        tx.commit()?;
        Ok(decision)
    }

    fn settle(
        &self,
        ticket: TicketId,
        findings: &[FindingId],
        name: &str,
        payload: &Value,
    ) -> Result<(), StoreError> {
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
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::ports::job_runner::JobKind;
    use crate::store::testing::{new_ticket, store, ticket};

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
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &findings[1..],
            surveyor: &[],
            new: &new,
            preexisting: &[],
        };
        let added = store.record_verify(held(id), verdict, verified).unwrap();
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
        assert_eq!(
            events[1].payload,
            json!({"open": [findings[1], added[0]], "surveyor": []})
        );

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

    fn verified(open: &[FindingId], surveyor: &[FindingId]) -> serde_json::Result<(String, Value)> {
        let payload = json!({"open": open, "surveyor": surveyor});
        Ok(("verify.done".to_string(), payload))
    }

    /// Surveyor settles a held finding while a verify that was sent it runs.
    /// The verify's answer cannot open it again.
    #[test]
    fn a_verify_cannot_reopen_a_finding_settled_while_it_ran() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies = ["UNDECIDED: flag name".to_string(), "off by one".to_string()];
        store.claim(id, "lane-a", LEASE).unwrap();
        let (_, findings) = store
            .record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed)
            .unwrap();
        let a = findings[0];
        store
            .settle_findings(id, &[a], "findings.settled", &json!({}))
            .unwrap();

        // Nor file a pre-existing ticket for it: its settlement is final.
        let filed = [(a, new_ticket("Pre-existing: flag name", &[]))];
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &[a],
            surveyor: &[a],
            new: &[],
            preexisting: &filed,
        };
        store.record_verify(held(id), verdict, verified).unwrap();

        assert_eq!(store.open_findings(id).unwrap(), Vec::new());
        let events = store.events(id).unwrap();
        let last = &events.last().unwrap().payload;
        assert_eq!(last, &json!({"open": [], "surveyor": []}));
        assert!(!events.iter().any(|e| e.name == "finding.filed"));
        assert_eq!(store.list_tickets().unwrap().len(), 1);
    }

    /// A verify that names a finding both open and pre-existing keeps it
    /// open and files nothing: an open finding still blocks this change.
    #[test]
    fn a_finding_left_open_is_not_filed_as_preexisting() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies = ["old crash".to_string()];
        store.claim(id, "lane-a", LEASE).unwrap();
        let (_, findings) = store
            .record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed)
            .unwrap();
        let filed = [(findings[0], new_ticket("Pre-existing: old crash", &[]))];
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &findings,
            surveyor: &[],
            new: &[],
            preexisting: &filed,
        };
        store.record_verify(held(id), verdict, verified).unwrap();

        let open: Vec<FindingId> = store
            .open_findings(id)
            .unwrap()
            .iter()
            .map(|f| f.id)
            .collect();
        assert_eq!(open, findings);
        let events = store.events(id).unwrap();
        assert!(!events.iter().any(|e| e.name == "finding.filed"));
        assert_eq!(store.list_tickets().unwrap().len(), 1);
    }

    /// A finding the verify says was there before this change closes, and
    /// gets one ticket however often a verify says so.
    #[test]
    fn a_preexisting_finding_closes_and_is_filed_once_with_the_verify() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies = ["old crash".to_string(), "new bug".to_string()];
        store.claim(id, "lane-a", LEASE).unwrap();
        let (_, findings) = store
            .record_review(
                held(id),
                ReviewKind::Behaviour,
                &commit,
                job,
                &bodies,
                reviewed,
            )
            .unwrap();
        let filed = [(findings[0], new_ticket("Pre-existing: old crash", &[]))];
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &findings[1..],
            surveyor: &[],
            new: &[],
            preexisting: &filed,
        };
        store.record_verify(held(id), verdict, verified).unwrap();

        let open: Vec<FindingId> = store
            .open_findings(id)
            .unwrap()
            .iter()
            .map(|f| f.id)
            .collect();
        assert_eq!(open, [findings[1]]);
        assert_eq!(store.list_tickets().unwrap().len(), 2);
        let names: Vec<String> = store
            .events(id)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["review.done", "finding.filed", "verify.done"]);
        let events = store.events(id).unwrap();
        assert_eq!(events[1].payload["finding"], json!(findings[0]));

        // A second verify naming it again files nothing: it is closed.
        store.record_verify(held(id), verdict, verified).unwrap();
        assert_eq!(store.list_tickets().unwrap().len(), 2);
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
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &[],
            surveyor: &[],
            new: &new,
            preexisting: &[],
        };
        let verify = store.record_verify(held(id), verdict, verified);
        assert!(matches!(verify, Err(StoreError::ClaimLost { .. })));
        assert_eq!(store.open_findings(id).unwrap().len(), 1);
        assert_eq!(store.events(id).unwrap().len(), 1);
    }
}
