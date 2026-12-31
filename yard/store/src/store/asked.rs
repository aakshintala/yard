//! The words each decision of a ticket answered, for the ticket read's
//! "Show the question" (`docs/design/console-api.md`, `decisions[].asked`).
//!
//! Edit it for: Which text a decision is shown as answering.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};
use crate::values::event::Event;
use crate::values::ids::TicketId;
use crate::values::step::ParkReason;

impl Store {
    /// The question each of `ticket`'s decisions answered, by the decision's
    /// number: the `asked` stored with an owner's answer, else, for an answer
    /// that released a `questions` or `question` park, what that park says was
    /// seen (P-11447). A decision with neither is left out.
    pub fn asked_texts(&self, ticket: TicketId) -> Result<BTreeMap<i64, String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT n, asked, CASE WHEN post IS NULL THEN after_seq END
             FROM decisions WHERE ticket_id = ?1 ORDER BY n",
        )?;
        let decisions = statement
            .query_map(params![ticket.0], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<Result<Vec<(i64, Option<String>, Option<i64>)>, _>>()?;
        if decisions.is_empty() {
            return Ok(BTreeMap::new());
        }
        // Of the decisions recorded after one event, the last: an answer is
        // written with its events, so none comes between.
        let last: BTreeMap<i64, i64> = decisions
            .iter()
            .filter_map(|(n, _, after)| Some(((*after)?, *n)))
            .collect();
        let mut found = BTreeMap::new();
        for (n, asked, after) in decisions {
            let asked = match (asked, after.filter(|after| last.get(after) == Some(&n))) {
                (Some(asked), _) => Some(asked),
                (None, Some(after)) => {
                    self.park_answered(ticket, after, &format!("D-{}-{n}", ticket.0))?
                }
                (None, None) => None,
            };
            if let Some(asked) = asked.filter(|asked| !asked.trim().is_empty()) {
                found.insert(n, asked);
            }
        }
        Ok(found)
    }
    /// Look up the immediate next record and the last park or release at the
    /// decision boundary; neither lookup loads the surrounding history.
    fn park_answered(
        &self,
        ticket: TicketId,
        after: i64,
        name: &str,
    ) -> Result<Option<String>, StoreError> {
        let next: Option<i64> = self
            .conn
            .query_row(
                "SELECT seq FROM events WHERE ticket_id = ?1 AND seq > ?2 ORDER BY seq LIMIT 1",
                params![ticket.0, after],
                |row| row.get(0),
            )
            .optional()?;
        let Some(next) = next.map(|seq| self.event_at(seq)).transpose()?.flatten() else {
            return Ok(None);
        };
        let answers = match next.name.as_str() {
            "questions.answered" | "question.answered" => true,
            crate::values::constants::UNPARKED => next.payload["ruling"] == name,
            _ => false,
        };
        if !answers {
            return Ok(None);
        }
        let mut names = vec!["parked"];
        names.extend(crate::values::constants::RELEASES);
        let park = self
            .newest_named(ticket, &names, after.saturating_add(1))?
            .pop();
        Ok(park
            .filter(|row| row.name == "parked")
            .and_then(|row| match Event::from_row(&row) {
                Ok(Event::Parked(report))
                    if matches!(report.reason, ParkReason::Questions | ParkReason::Question) =>
                {
                    Some(report.seen)
                }
                _ => None,
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::DecisionKind;
    use crate::store::testing::{store, ticket};
    use crate::values::step::{ParkReport, Step};
    use serde_json::json;

    #[test]
    fn asked_uses_the_park_at_the_decision_and_the_immediate_next_event() {
        let (mut store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let report = ParkReport {
            step: Step::Questions,
            reason: ParkReason::Questions,
            seen: "Which option?".into(),
            logs: vec![],
        };
        let (name, payload) = Event::Parked(report).to_row().unwrap();
        store.append_event(id, &name, &payload).unwrap();
        let decision = store
            .record_decision(id, DecisionKind::Team, "answer", None, None, None)
            .unwrap();
        store
            .append_event(id, "questions.answered", &json!({}))
            .unwrap();
        for _ in 0..100 {
            store.append_event(id, "padding", &json!({})).unwrap();
        }
        let later = store
            .record_decision(id, DecisionKind::Team, "later", None, None, None)
            .unwrap();
        store.append_event(id, "padding", &json!({})).unwrap();
        store
            .append_event(id, "question.answered", &json!({}))
            .unwrap();
        let operation = crate::store::testing::count_operation(&mut store);
        let texts = store.asked_texts(id).unwrap();
        assert_eq!(
            texts.get(&decision.n).map(String::as_str),
            Some("Which option?")
        );
        assert!(!texts.contains_key(&later.n));
        assert!(operation.taken().event_rows < 10);
    }
}
