//! A role corrects the cause of open findings (`yard finding cause`, t-757):
//! a verify that gave a code defect the cause `environment` parks its ticket
//! for the coordinator, and an unpark alone parks it again while the cause
//! stands (review-rounds.md, section 1d).
//!
//! Edit it for: Which causes a role may set, and when the correction lifts a
//! park.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::{Cause, DecisionKind, Store, StoreError, text};
use crate::values::event::Event;
use crate::values::ids::{FindingId, TicketId};
use crate::values::step::ParkReason;

/// Where the reason for a correction is: a decision already recorded on the
/// ticket, or the words of a new `role` decision.
#[derive(Debug, Clone, Copy)]
pub enum CauseReason<'a> {
    Decision(&'a str),
    Text(&'a str),
}

/// What [`Store::set_finding_causes`] did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CauseSet {
    pub ticket: TicketId,
    pub findings: Vec<FindingId>,
    pub cause: Cause,
    /// The decision that holds the reason, `D-<ticket>-<n>`.
    pub ruling: String,
    /// The ticket's `environment` park was lifted: no open finding of it
    /// has that cause any more.
    pub lifted: bool,
}

impl Store {
    /// Give each of `findings`, open findings of one ticket, the cause
    /// `cause` (one a verify may give), and append `findings.cause_set` by
    /// `by` naming the decision `reason` gives, in one transaction. When
    /// the ticket's open park is `environment` and no open finding has that
    /// cause after it, `unparked` with the decision as its ruling follows,
    /// so the fix runs and is not parked again.
    pub fn set_finding_causes(
        &self,
        findings: &[FindingId],
        cause: Cause,
        reason: CauseReason<'_>,
        by: &str,
    ) -> Result<CauseSet, StoreError> {
        let Some(first) = findings.first() else {
            return Err(StoreError::OwnerSaid("name a finding".to_string()));
        };
        let tx = self.transaction()?;
        let ticket = self.ticket_of_finding(*first)?;
        if !Cause::VERIFY.contains(&cause) {
            let allowed: Vec<String> = Cause::VERIFY.iter().map(Cause::to_string).collect();
            return Err(StoreError::Refused {
                ticket,
                reason: format!(
                    "a finding's cause is set to one of {}, not {cause}",
                    allowed.join(", ")
                ),
            });
        }
        let open = self.open_findings(ticket)?;
        for finding in findings {
            let on = self.ticket_of_finding(*finding)?;
            if on != ticket {
                return Err(StoreError::Refused {
                    ticket,
                    reason: format!(
                        "finding {finding} is on {on}, not {ticket}: correct one ticket's \
                         findings at a time"
                    ),
                });
            }
            if !open.iter().any(|known| known.id == *finding) {
                return Err(StoreError::NotOpen {
                    ticket,
                    finding: *finding,
                });
            }
        }
        let decision = match reason {
            CauseReason::Decision(name) => {
                let decision = self.decision_named(name)?;
                if decision.ticket != Some(ticket) {
                    return Err(StoreError::Refused {
                        ticket,
                        reason: format!("{name} is not a decision on {ticket}"),
                    });
                }
                if let Some(reason) = self.not_for_a_ticket(&decision)? {
                    return Err(StoreError::Refused { ticket, reason });
                }
                decision
            }
            CauseReason::Text(words) if words.trim().is_empty() => {
                return Err(StoreError::Refused {
                    ticket,
                    reason: "the reason is blank".to_string(),
                });
            }
            CauseReason::Text(words) => self.insert_decision(
                ticket,
                DecisionKind::Role,
                words.trim(),
                None,
                Some(by),
                None,
            )?,
        };
        let stored = text(&cause)?;
        for finding in findings {
            self.conn.execute(
                "UPDATE findings SET cause = ?2 WHERE id = ?1",
                params![finding.0, stored],
            )?;
        }
        let (name, payload) = Event::FindingsCauseSet {
            findings: findings.to_vec(),
            cause,
            by: by.to_string(),
            ruling: decision.name(),
        }
        .to_row()?;
        self.append_event(ticket, &name, &payload)?;
        let park = self.open_park_event(ticket)?;
        let environment = park.as_ref().is_some_and(|row| {
            matches!(Event::from_row(row), Ok(Event::Parked(report)) if report.reason == ParkReason::Environment)
        });
        let lifted = environment
            && self
                .lenient(ticket)?
                .facts
                .environment_findings()
                .is_empty();
        if lifted {
            let (name, payload) = Event::Unparked {
                by: by.to_string(),
                ruling: Some(decision.name()),
                findings: Vec::new(),
                not_a_gap: false,
                causes: super::Causes::new(),
                ci_job: None,
                waive_proof: false,
                recheck: false,
                why: None,
                pushed: None,
            }
            .to_row()?;
            self.append_event(ticket, &name, &payload)?;
        }
        tx.commit()?;
        Ok(CauseSet {
            ticket,
            findings: findings.to_vec(),
            cause,
            ruling: decision.name(),
            lifted,
        })
    }

    /// The ticket whose review raised `finding`.
    fn ticket_of_finding(&self, finding: FindingId) -> Result<TicketId, StoreError> {
        self.conn
            .query_row(
                "SELECT reviews.ticket_id FROM findings
                 JOIN reviews ON reviews.id = findings.review_id
                 WHERE findings.id = ?1",
                [finding.0],
                |row| row.get(0).map(TicketId),
            )
            .optional()?
            .ok_or_else(|| StoreError::OwnerSaid(format!("no finding has the id {finding}")))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::*;
    use crate::store::testing::{store, ticket};
    use crate::store::{Causes, Held, ReviewKind, Verdict};
    use crate::values::ids::{CommitSha, ReviewId};
    use crate::values::runner::JobKind;
    use crate::values::step::{ParkReport, Step};

    const LEASE: Duration = Duration::from_secs(60);

    fn held(ticket: TicketId) -> Held<'static> {
        Held {
            ticket,
            holder: "lane-a",
            lease: LEASE,
        }
    }

    fn reviewed(review: ReviewId, findings: &[FindingId]) -> serde_json::Result<(String, Value)> {
        Event::Reviewed {
            job: crate::values::ids::JobId(1),
            review,
            commit: CommitSha("c1".to_string()),
            findings: findings.to_vec(),
            kind: ReviewKind::Code,
            causes: Vec::new(),
            node: None,
        }
        .to_row()
    }

    fn verified(
        open: &[FindingId],
        surveyor: &[FindingId],
        causes: &Causes,
        unsent: &[FindingId],
    ) -> serde_json::Result<(String, Value)> {
        Event::Verified {
            job: crate::values::ids::JobId(1),
            commit: CommitSha("c2".to_string()),
            open: open.to_vec(),
            surveyor: surveyor.to_vec(),
            causes: causes.clone(),
            failed: Vec::new(),
            refused: Vec::new(),
            unsent: unsent.to_vec(),
            reading: None,
            unquoted: Vec::new(),
            node: None,
            warning: None,
        }
        .to_row()
    }

    /// A ticket whose verify gave both of its findings the cause
    /// `environment`, parked `environment` at the fix: t-569.
    fn environment_parked(store: &Store) -> (TicketId, Vec<FindingId>) {
        let id = ticket(store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        store.claim(id, "lane-a", LEASE).unwrap();
        let bodies = [
            (
                "src/a.rs:3 drops the last item".to_string(),
                Cause::Implementation,
            ),
            (
                "src/b.rs:9 panics on empty".to_string(),
                Cause::Implementation,
            ),
        ];
        let (_, findings) = store
            .record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed)
            .unwrap();
        let causes: Vec<(FindingId, Cause)> = findings
            .iter()
            .map(|id| (*id, Cause::Environment))
            .collect();
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &findings,
            surveyor: &[],
            blocks_main: &[],
            new: &[],
            preexisting: &[],
            causes: &causes,
            elsewhere: &[],
            branch: &[],
        };
        store.record_verify(held(id), verdict, verified).unwrap();
        let (name, payload) = Event::Parked(ParkReport {
            step: Step::Fix,
            reason: ParkReason::Environment,
            seen: String::new(),
            logs: Vec::new(),
        })
        .to_row()
        .unwrap();
        store.append_event(id, &name, &payload).unwrap();
        (id, findings)
    }

    fn cause_of(store: &Store, ticket: TicketId, finding: FindingId) -> Cause {
        store
            .open_findings(ticket)
            .unwrap()
            .into_iter()
            .find(|known| known.id == finding)
            .unwrap()
            .cause
    }

    #[test]
    fn correcting_the_last_environment_cause_lifts_the_park() {
        let (mut store, _) = store();
        let (id, findings) = environment_parked(&store);
        for _ in 0..100 {
            store.append_event(id, "ticket.notes", &json!({})).unwrap();
        }
        let operation = crate::store::testing::count_operation(&mut store);

        // One corrected: the other still parks the fix, so no unpark.
        let first = store
            .set_finding_causes(
                &findings[..1],
                Cause::Implementation,
                CauseReason::Text("a file and line with a failing case is the change's"),
                "coordinator",
            )
            .unwrap();
        assert_eq!(first.ticket, id);
        assert_eq!(first.ruling, format!("D-{}-1", id.0));
        assert!(!first.lifted);
        assert!(operation.taken().event_rows < 10);
        assert_eq!(cause_of(&store, id, findings[0]), Cause::Implementation);
        assert_eq!(cause_of(&store, id, findings[1]), Cause::Environment);
        let rows = store.events(id).unwrap();
        let last = rows.last().unwrap();
        assert_eq!(last.name, "findings.cause_set");
        // A partial correction leaves the park the last record that counts.
        assert_eq!(
            crate::store::last_record(&rows).map(|r| r.name.as_str()),
            Some("parked")
        );
        assert_eq!(
            last.payload,
            json!({
                "findings": [findings[0]],
                "cause": "implementation",
                "by": "coordinator",
                "ruling": first.ruling,
            })
        );

        // The second, under the decision already recorded: the park lifts.
        let second = store
            .set_finding_causes(
                &findings[1..],
                Cause::TestGap,
                CauseReason::Decision(&first.ruling),
                "coordinator",
            )
            .unwrap();
        assert!(second.lifted);
        assert_eq!(second.ruling, first.ruling);
        assert_eq!(cause_of(&store, id, findings[1]), Cause::TestGap);
        let rows = store.events(id).unwrap();
        let names: Vec<&str> = rows.iter().rev().take(2).map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["unparked", "findings.cause_set"]);
        assert_eq!(
            rows.last().unwrap().payload,
            json!({"by": "coordinator", "ruling": first.ruling})
        );
    }

    #[test]
    fn a_correction_is_refused_for_a_bad_finding_cause_or_decision() {
        let (store, _) = store();
        let (id, findings) = environment_parked(&store);
        let (other, _) = environment_parked(&store);
        let elsewhere = store
            .set_finding_causes(
                &store.open_findings(other).unwrap()[..1]
                    .iter()
                    .map(|f| f.id)
                    .collect::<Vec<_>>(),
                Cause::Implementation,
                CauseReason::Text("why"),
                "coordinator",
            )
            .unwrap();
        let before = store.events(id).unwrap().len();
        let refused = [
            // No finding has this id.
            store.set_finding_causes(
                &[FindingId(999)],
                Cause::Implementation,
                CauseReason::Text("why"),
                "coordinator",
            ),
            // A finding of another ticket mixed in.
            store.set_finding_causes(
                &[findings[0], elsewhere.findings[0]],
                Cause::Implementation,
                CauseReason::Text("why"),
                "coordinator",
            ),
            // A cause no verify gives.
            store.set_finding_causes(
                &findings[..1],
                Cause::Disputed,
                CauseReason::Text("why"),
                "coordinator",
            ),
            // A decision on another ticket.
            store.set_finding_causes(
                &findings[..1],
                Cause::Implementation,
                CauseReason::Decision(&elsewhere.ruling),
                "coordinator",
            ),
            // No reason.
            store.set_finding_causes(
                &findings[..1],
                Cause::Implementation,
                CauseReason::Text("  "),
                "coordinator",
            ),
        ];
        for result in refused {
            assert!(result.is_err(), "{result:?}");
        }
        assert_eq!(store.events(id).unwrap().len(), before);
        assert_eq!(cause_of(&store, id, findings[0]), Cause::Environment);

        // A settled finding is not open: its cause is not corrected.
        store
            .settle_findings(id, &findings[..1], "findings.settled", &json!({}))
            .unwrap();
        let closed = store.set_finding_causes(
            &findings[..1],
            Cause::Implementation,
            CauseReason::Text("why"),
            "coordinator",
        );
        assert!(matches!(closed, Err(StoreError::NotOpen { .. })));
    }

    /// A recorder-only record is no reason for a finding's cause: yardd acts
    /// on it, and yardd is not its recorder (D-1452-1).
    #[test]
    fn a_recorder_only_record_is_no_reason_for_a_cause() {
        let (store, _clock) = store();
        let (id, findings) = environment_parked(&store);
        let said = crate::store::OwnerSaid {
            ticket: Some(id),
            topic: None,
            text: "Yes.",
            recorded_by: "surveyor",
            said_at: store.now(),
        };
        let terms = crate::store::Terms {
            keep_list: Some(crate::store::KeepItem::Spend),
            ..Default::default()
        };
        let name = store.record_owner_said_with(&said, &terms).unwrap().name();
        let refused = store.set_finding_causes(
            &findings[..1],
            Cause::Implementation,
            CauseReason::Decision(&name),
            "surveyor",
        );
        assert!(
            matches!(refused, Err(StoreError::Refused { ref reason, .. })
                if reason.contains("for surveyor only")),
            "{refused:?}"
        );
    }
}
