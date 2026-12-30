//! The words each decision of a ticket answered, for the ticket read's
//! "Show the question" (`docs/design/console-api.md`, `decisions[].asked`).
//!
//! Edit it for: Which text a decision is shown as answering.

use std::collections::BTreeMap;

use rusqlite::params;

use super::decisions::open_park_report;
use super::{EventRow, Store, StoreError};
use crate::values::ids::TicketId;
use crate::values::step::ParkReason;

impl Store {
    /// The question each of `ticket`'s decisions answered, by the decision's
    /// number: the `asked` stored with an owner's answer, else, for an answer
    /// that released a `questions` or `question` park, what that park says was
    /// seen (P-11447). A decision with neither is left out.
    pub(crate) fn asked_texts(
        &self,
        ticket: TicketId,
    ) -> Result<BTreeMap<i64, String>, StoreError> {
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
        let rows = self.events(ticket)?;
        // Of the decisions recorded after one event, the last: an answer is
        // written with its events, so none comes between.
        let last: BTreeMap<i64, i64> = decisions
            .iter()
            .filter_map(|(n, _, after)| Some(((*after)?, *n)))
            .collect();
        Ok(decisions
            .into_iter()
            .filter_map(|(n, asked, after)| {
                let asked = asked.or_else(|| {
                    let after = after.filter(|after| last.get(after) == Some(&n))?;
                    park_answered(&rows, after, &format!("D-{}-{n}", ticket.0))
                })?;
                (!asked.trim().is_empty()).then_some((n, asked))
            })
            .collect())
    }
}

/// What was seen by the questions park that the decision `name`, the last one
/// recorded after the event `after`, released. An answer's own events follow
/// it in one transaction, so the next event says whether it answered.
fn park_answered(rows: &[EventRow], after: i64, name: &str) -> Option<String> {
    let (before, since) = rows.split_at(rows.partition_point(|row| row.seq <= after));
    let next = since.first()?;
    let answers = match next.name.as_str() {
        "questions.answered" | "question.answered" => true,
        crate::values::constants::UNPARKED => next.payload["ruling"] == name,
        _ => false,
    };
    if !answers {
        return None;
    }
    let park = open_park_report(before)?;
    matches!(park.reason, ParkReason::Questions | ParkReason::Question).then_some(park.seen)
}
