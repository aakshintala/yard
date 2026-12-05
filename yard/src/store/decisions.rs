//! Decisions on a ticket: what its resolution note states.

use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{EventRow, Store, StoreError, text};
use crate::conductor::{Event, ParkReason};
use crate::types::{TicketId, Timestamp};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    /// An owner answer, recorded as the owner's.
    Owner,
    /// A team decision; it counts once a second role ratifies it.
    Team,
    /// A role's answer to the question pass, its ruling on findings held
    /// for it, or its note on an unpark. Settled when recorded. The owner's
    /// note on a console unpark is `Owner`.
    Role,
    /// An owner answer given in a role's session and recorded by that role
    /// (`docs/design/identities.md`, section 4a). It counts as an owner
    /// answer until the owner retracts it.
    OwnerSession,
}

/// What an unpark by `by` appends before `unparked`: `rounds.acknowledged` by
/// the same actor when the park it releases is a `round_limit` one, since
/// unparking that park is the acknowledgement; nothing otherwise. The park it
/// releases is the last `parked` after the last release, so a `tier.set`, an
/// ack or a `park.moved` between the park and the unpark does not hide it.
pub fn round_limit_acknowledgement(
    rows: &[EventRow],
    by: &str,
) -> Result<Vec<(String, Value)>, serde_json::Error> {
    if open_park(rows) != Some(ParkReason::RoundLimit) {
        return Ok(Vec::new());
    }
    Ok(vec![
        Event::RoundsAcknowledged { by: by.to_string() }.to_row()?,
    ])
}

/// The reason of the park an unpark would release: the last `parked` after
/// the last release.
fn open_park(rows: &[EventRow]) -> Option<ParkReason> {
    let open = rows
        .iter()
        .rposition(|row| crate::dispatcher::RELEASES.contains(&row.name.as_str()))
        .map_or(rows, |at| &rows[at + 1..]);
    // A park this build cannot read is none it knows the rules of.
    match open
        .iter()
        .rev()
        .find(|row| row.name == "parked")
        .map(Event::from_row)
    {
        Some(Ok(Event::Parked(report))) => Some(report.reason),
        _ => None,
    }
}

/// Refuse a bare unpark of a park that only a ruling releases.
fn ruling_needed(ticket: TicketId, rows: &[EventRow]) -> Result<(), StoreError> {
    match open_park(rows) {
        Some(reason) if reason.needs_ruling() => Err(StoreError::Refused {
            ticket,
            reason: format!(
                "{ticket} is parked {}: a role rules to release it, with `yard unpark --ruling`",
                text(&reason)?
            ),
        }),
        _ => Ok(()),
    }
}

/// Refuse a role's unpark of a `denied` park whose one retry is spent: only
/// `--override --ran` releases it (parks.md, `denied`), or the owner. A park
/// of the owner's, moved there, is released by the owner.
fn refuse_spent_retry(ticket: TicketId, by: &str, rows: &[EventRow]) -> Result<(), StoreError> {
    match super::overrides::spent_retry(rows) {
        Some(command) if by != super::posts::OWNER => Err(StoreError::Refused {
            ticket,
            reason: format!(
                "{ticket} is parked `denied` and its one retry of `{command}` is spent: the \
                 role that made or ratified the decision releases it with `yard unpark \
                 --override --decision <D> --ran`, or the park moves to the owner"
            ),
        }),
        _ => Ok(()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Decision {
    /// The ticket it is on; none for a decision whose subject is a topic
    /// that names no ticket.
    pub ticket: Option<TicketId>,
    /// The board topic it is on, for an owner answer recorded in session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<i64>,
    /// Counts from 1 per ticket, or per topic when there is no ticket.
    pub n: i64,
    pub kind: DecisionKind,
    /// The decision in one sentence.
    pub text: String,
    /// The doc or ADR that holds the reason.
    pub doc: Option<String>,
    /// The role that decided, when recorded.
    pub decided_by: Option<String>,
    /// The role that ratified a team decision.
    pub ratified_by: Option<String>,
    /// When it was ratified.
    pub ratified_at: Option<Timestamp>,
    /// When it was recorded.
    pub at: Timestamp,
    /// The role that recorded an owner answer given in its session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recorded_by: Option<String>,
    /// When the owner said an answer recorded in session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub said_at: Option<Timestamp>,
    /// When the owner retracted it; it no longer counts from then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retracted_at: Option<Timestamp>,
    /// The id an imported ruling had before yard (move.md section 3). A
    /// command that takes a decision's name takes this too.
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// The comment an imported ruling or plan came from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl Decision {
    /// The id the roles and the note use: `D-<ticket>-<n>`, or
    /// `D-P<topic>-<n>` for one on a topic with no ticket.
    pub fn name(&self) -> String {
        match (self.ticket, self.topic) {
            (None, Some(topic)) => format!("D-P{topic}-{}", self.n),
            (ticket, _) => format!("D-{}-{}", ticket.map_or(0, |t| t.0), self.n),
        }
    }

    /// An owner answer, or a team decision that has been ratified, and not
    /// retracted.
    pub fn settled(&self) -> bool {
        self.retracted_at.is_none()
            && (self.kind != DecisionKind::Team || self.ratified_by.is_some())
    }
}

impl Store {
    /// Record a decision on `ticket`, made by `decided_by`, and return it
    /// with its number. A decision given `ratified_by` is ratified now.
    pub fn record_decision(
        &self,
        ticket: TicketId,
        kind: DecisionKind,
        sentence: &str,
        doc: Option<&str>,
        decided_by: Option<&str>,
        ratified_by: Option<&str>,
    ) -> Result<Decision, StoreError> {
        let tx = self.transaction()?;
        let decision =
            self.insert_decision(ticket, kind, sentence, doc, decided_by, ratified_by)?;
        tx.commit()?;
        Ok(decision)
    }

    /// Record `by`'s decision on `ticket` and append events, in one
    /// transaction: `yard answer` records the answer with
    /// `questions.answered` and `unparked`. `before` reads the ticket's
    /// record inside the transaction and returns the events to append first;
    /// when it refuses, nothing is written. `events` makes the events that
    /// follow of the decision. A release of a `workflow_edit` park records the
    /// role's push before them, or refuses (`Store::release_workflow_edit`).
    pub fn record_answer(
        &self,
        ticket: TicketId,
        kind: DecisionKind,
        by: &str,
        sentence: &str,
        before: impl FnOnce(&[EventRow]) -> Result<Vec<(String, Value)>, String>,
        events: impl FnOnce(&Decision) -> Vec<(String, Value)>,
    ) -> Result<Decision, StoreError> {
        let tx = self.join()?;
        let rows = self.events(ticket)?;
        let refused = |reason| StoreError::Refused { ticket, reason };
        let mut before = before(&rows).map_err(refused)?;
        // A release of a `workflow_edit` park records the role's push
        // first, or refuses.
        let pushed = self.release_workflow_edit(ticket, &rows).map_err(refused)?;
        before.splice(0..0, pushed);
        let decision = self.insert_decision(ticket, kind, sentence, None, Some(by), None)?;
        for (name, payload) in before.into_iter().chain(events(&decision)) {
            self.append_event(ticket, &name, &payload)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(decision)
    }

    /// A bare `yard unpark`: append `unparked` by `by` (after
    /// `rounds.acknowledged` by `by` when the park it releases is a `round_limit`
    /// park, see [`round_limit_acknowledgement`]), with `ruling` the
    /// newest settled decision recorded on `ticket` after its last `parked`
    /// was written, when there is one, in one transaction. Order is by the
    /// record's `seq`, which a clock cannot give: a decision written in the
    /// same millisecond as the park still counts. A decision from before
    /// `after_seq` existed is ordered by its time. `check` runs inside it; when it
    /// refuses, nothing is written. A `workflow_edit` park's release records
    /// the role's push first, or refuses.
    pub fn unpark(
        &self,
        ticket: TicketId,
        by: &str,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<EventRow, StoreError> {
        let tx = self.join()?;
        check().map_err(|reason| StoreError::Refused { ticket, reason })?;
        let rows = self.events(ticket)?;
        refuse_spent_retry(ticket, by, &rows)?;
        ruling_needed(ticket, &rows)?;
        let pushed = self
            .release_workflow_edit(ticket, &rows)
            .map_err(|reason| StoreError::Refused { ticket, reason })?;
        let acknowledged = round_limit_acknowledgement(&rows, by)?;
        let parked = rows.into_iter().rev().find(|row| row.name == "parked");
        let ruling = match parked {
            Some(park) => {
                let mut statement = self.conn.prepare(
                    "SELECT n FROM decisions
                     WHERE ticket_id = ?1
                       AND retracted_at IS NULL
                       AND (kind != 'team' OR ratified_by IS NOT NULL)
                       AND (after_seq >= ?2 OR (after_seq IS NULL AND at > ?3))
                     ORDER BY n DESC",
                )?;
                let candidates = statement
                    .query_map(params![ticket.0, park.seq, park.at.0], |row| {
                        row.get::<_, i64>(0)
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                // The newest that counts: an owner answer in session that a
                // later owner answer replaced is no ruling.
                let mut found = None;
                for n in candidates {
                    let name = format!("D-{}-{n}", ticket.0);
                    let decision = self.decision_named(&name)?;
                    if decision.kind != DecisionKind::OwnerSession
                        || self.owner_answer_holds(&decision)?
                    {
                        found = Some(name);
                        break;
                    }
                }
                found
            }
            None => None,
        };
        let mut payload = serde_json::json!({ "by": by });
        if let Some(ruling) = ruling {
            payload["ruling"] = Value::String(ruling);
        }
        for (name, payload) in pushed.iter().chain(&acknowledged) {
            self.append_event(ticket, name, payload)?;
        }
        let row = self.append_event(ticket, "unparked", &payload)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    /// An unpark with a ruling (`yard unpark --ruling`, the console's unpark
    /// with a note), in one transaction: `rounds.acknowledged` by `by` when
    /// the park is a `round_limit` one, `ruling` recorded as a decision of
    /// `kind` by `by` with `doc`, then `unparked` naming it and, as
    /// `findings`, the open `spec_gap` findings no ruling has answered yet
    /// (review-rounds.md, section 1d). With `body`, the ruling changes what
    /// the ticket asks: the ticket's body becomes `body`, its revision is
    /// raised, and `ticket.body_changed` keeps the old body, before
    /// `unparked` (section 1g). `check` runs first, inside the transaction;
    /// when it refuses, nothing is written.
    #[allow(clippy::too_many_arguments)]
    pub fn unpark_with_ruling(
        &self,
        ticket: TicketId,
        kind: DecisionKind,
        by: &str,
        ruling: &str,
        doc: Option<&str>,
        body: Option<&str>,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<Decision, StoreError> {
        let tx = self.join()?;
        check().map_err(|reason| StoreError::Refused { ticket, reason })?;
        let rows = self.events(ticket)?;
        let pushed = self
            .release_workflow_edit(ticket, &rows)
            .map_err(|reason| StoreError::Refused { ticket, reason })?;
        refuse_spent_retry(ticket, by, &rows)?;
        let acknowledged = round_limit_acknowledgement(&rows, by)?;
        let events = rows
            .iter()
            .map(Event::from_row)
            .collect::<Result<Vec<_>, _>>()?;
        let facts = crate::conductor::Facts::fold(&events);
        // A ruling on an `environment` park, which a verify's findings raise
        // ahead of a spec gap, answers the repair of the host: the verify
        // that runs after it decides whether a gap still stands and asks its
        // taker then (review-rounds.md, section 1d).
        let findings = match facts.environment_findings().is_empty() {
            true => facts.spec_gaps(),
            false => Vec::new(),
        };
        let decision = self.insert_decision(ticket, kind, ruling, doc, Some(by), None)?;
        if let Some(body) = body {
            self.change_body(ticket, body, &decision.name(), by)?;
        }
        for (name, payload) in pushed.iter().chain(&acknowledged) {
            self.append_event(ticket, name, payload)?;
        }
        let unparked = Event::Unparked {
            by: by.to_string(),
            ruling: Some(decision.name()),
            findings,
        };
        let (name, payload) = unparked.to_row()?;
        self.append_event(ticket, &name, &payload)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(decision)
    }

    /// Replace `ticket`'s body with `body`, raise its revision and append
    /// [`super::TICKET_BODY_CHANGED`] naming `ruling`, inside the caller's
    /// transaction. A closed ticket is refused.
    fn change_body(
        &self,
        ticket: TicketId,
        body: &str,
        ruling: &str,
        by: &str,
    ) -> Result<(), StoreError> {
        let before = self.ticket(ticket)?;
        if before.state == super::TicketState::Closed {
            return Err(StoreError::Closed(ticket));
        }
        let revision = before.revision + 1;
        self.conn.execute(
            "UPDATE tickets SET body = ?1, revision = ?2 WHERE id = ?3",
            params![body, revision, ticket.0],
        )?;
        self.append_event(
            ticket,
            super::TICKET_BODY_CHANGED,
            &serde_json::json!({
                "ticket": ticket,
                "old": before.body,
                "ruling": ruling,
                "by": by,
                "revision": revision,
            }),
        )?;
        Ok(())
    }

    /// Insert a decision, inside the caller's transaction.
    pub(super) fn insert_decision(
        &self,
        ticket: TicketId,
        kind: DecisionKind,
        sentence: &str,
        doc: Option<&str>,
        decided_by: Option<&str>,
        ratified_by: Option<&str>,
    ) -> Result<Decision, StoreError> {
        self.ticket(ticket)?;
        let now = self.now();
        let ratified_at = ratified_by.map(|_| now);
        let n: i64 = self.conn.query_row(
            "INSERT INTO decisions
                 (ticket_id, n, kind, text, doc, decided_by, ratified_by, ratified_at, at,
                  after_seq)
             SELECT ?1, COALESCE(MAX(n), 0) + 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                    (SELECT MAX(seq) FROM events WHERE ticket_id = ?1)
             FROM decisions WHERE ticket_id = ?1
             RETURNING n",
            params![
                ticket.0,
                text(&kind)?,
                sentence,
                doc,
                decided_by,
                ratified_by,
                ratified_at.map(|at| at.0),
                now.0
            ],
            |row| row.get(0),
        )?;
        Ok(Decision {
            ticket: Some(ticket),
            topic: None,
            n,
            kind,
            text: sentence.to_string(),
            doc: doc.map(str::to_string),
            decided_by: decided_by.map(str::to_string),
            ratified_by: ratified_by.map(str::to_string),
            ratified_at,
            at: now,
            recorded_by: None,
            said_at: None,
            retracted_at: None,
            reference: None,
            url: None,
        })
    }

    /// A ticket's decisions, in the order they were made.
    pub fn decisions(&self, ticket: TicketId) -> Result<Vec<Decision>, StoreError> {
        self.select_decisions("WHERE ticket_id = ?1 ORDER BY n", params![ticket.0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{store, ticket};

    #[test]
    fn decisions_are_numbered_per_ticket_and_read_back_in_order() {
        let (store, clock) = store();
        let one = ticket(&store, "one", &[]).id;
        let two = ticket(&store, "two", &[]).id;
        let first = store
            .record_decision(
                one,
                DecisionKind::Owner,
                "Use a fade.",
                Some("docs/tui.md"),
                Some("owner"),
                None,
            )
            .unwrap();
        store
            .record_decision(two, DecisionKind::Team, "Other.", None, None, None)
            .unwrap();
        clock.advance(std::time::Duration::from_millis(5));
        let second = store
            .record_decision(
                one,
                DecisionKind::Team,
                "Keep it.",
                None,
                Some("surveyor"),
                Some("flywheel"),
            )
            .unwrap();
        assert_eq!(first.name(), "D-1-1");
        assert_eq!(second.name(), "D-1-2");
        assert_eq!(first.ratified_at, None);
        assert_eq!(second.decided_by.as_deref(), Some("surveyor"));
        assert_eq!(second.ratified_at, Some(store.now()));
        assert_eq!(store.decisions(one).unwrap(), vec![first, second]);
        assert!(store.decisions(two).unwrap()[0].n == 1);
        assert!(!store.decisions(two).unwrap()[0].settled());
    }

    /// A bare unpark names no unratified team decision as its ruling, though
    /// it was recorded after the park; a ratified one it names.
    #[test]
    fn an_unratified_team_decision_is_no_ruling() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let park = serde_json::json!({"step": "fix", "reason": "round_limit", "seen": ""});
        let team = |ratified| {
            clock.advance(std::time::Duration::from_millis(5));
            store
                .record_decision(
                    id,
                    DecisionKind::Team,
                    "Maybe.",
                    None,
                    Some("surveyor"),
                    ratified,
                )
                .unwrap()
        };
        store.append_event(id, "parked", &park).unwrap();
        team(None);
        let row = store.unpark(id, "flywheel", || Ok(())).unwrap();
        assert_eq!(row.payload.get("ruling"), None);
        store.append_event(id, "parked", &park).unwrap();
        team(Some("flywheel"));
        let row = store.unpark(id, "flywheel", || Ok(())).unwrap();
        assert_eq!(row.payload["ruling"], "D-1-2");
    }
}
