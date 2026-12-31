//! What `yard import github` writes (`docs/design/move.md`, section 3): one
//! issue's ticket, with its holds, edges, gates, park, rulings and plan, in
//! one transaction; and the end of `issue` holds whose issue has closed.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::json;

use super::decisions::DecisionKind;
use super::tickets::{Hold, Moved, NewTicket, PRIORITY_WHY_MAX, Ticket, TicketKind};
use super::{Store, StoreError};
use crate::values::ids::{IssueNumber, Priority, TicketId, Tier, Timestamp};

/// The body of a gate ticket the import makes.
pub(crate) const GATE_BODY: &str =
    "Made by the import. Close this when it is true; every ticket behind it is then free.";

/// The `by` of a priority or `fixes_main` mark set from an issue's label
/// (D-137-1). Not a role: it holds no authority and names no one.
pub(crate) const IMPORT_BY: &str = "import";

/// What an issue's labels set when its ticket is made (order.md section 5):
/// each the label it came from, `None` when no configured label matched.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct FromLabels {
    /// A `low_labels` label: the ticket is `low`.
    pub(crate) low: Option<String>,
    /// A `fixes_main_labels` label: the ticket is marked `fixes_main`.
    pub(crate) fixes_main: Option<String>,
}

/// `label <name>`, the `why` of a priority or mark set from a label, cut on
/// a character boundary to the longest `why` a priority takes: a long label
/// must not make the store refuse the ticket.
fn label_why(label: &str) -> String {
    let mut why = format!("label {label}");
    let mut end = why.len().min(PRIORITY_WHY_MAX);
    while !why.is_char_boundary(end) {
        end -= 1;
    }
    why.truncate(end);
    why
}

/// Text the import carries from one comment: a ruling, or the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportedText {
    pub(crate) text: String,
    /// `github:<login>`.
    pub(crate) author: String,
    pub(crate) url: String,
    /// A ruling's old id; none for the plan.
    pub(crate) reference: Option<String>,
}

/// The plan comment of an imported ticket, kept as a note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct TicketNote {
    pub(crate) text: String,
    /// `github:<login>`.
    pub(crate) author: String,
    /// The comment it came from.
    pub(crate) url: String,
    pub(crate) at: Timestamp,
}

/// One issue's ticket as the import writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportedTicket {
    /// `blocked_by` is left empty: edges are named by issue below.
    pub(crate) new: NewTicket,
    pub(crate) moved: Moved,
    pub(crate) filed_by: String,
    pub(crate) holds: Vec<Hold>,
    /// Issues of the repo whose tickets block this one. One with no ticket
    /// when this is written becomes an `issue` hold instead.
    pub(crate) blocked_by: Vec<IssueNumber>,
    /// Titles of the gate tickets that block this one.
    pub(crate) gates: Vec<String>,
    /// The park's taker and `seen`, with reason `imported`.
    pub(crate) park: Option<(String, String)>,
    pub(crate) rulings: Vec<ImportedText>,
    /// The newest plan comment, written as a note and not as a decision.
    pub(crate) plan: Option<ImportedText>,
    /// The priority and mark the issue's labels set.
    pub(crate) from_labels: FromLabels,
}

impl Store {
    /// The ticket of the repo's issue, if one exists.
    pub(crate) fn ticket_for_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
    ) -> Result<Option<TicketId>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM tickets WHERE repo = ?1 AND github_issue = ?2",
                params![repo, issue.0],
                |row| row.get(0),
            )
            .optional()?
            .map(TicketId))
    }

    /// The gate ticket an import made for `title` in `repo`, open or closed.
    pub(crate) fn gate_ticket(
        &self,
        repo: &str,
        title: &str,
    ) -> Result<Option<TicketId>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM tickets
                 WHERE repo = ?1 AND title = ?2 AND body = ?3 AND internal = 1
                   AND github_issue IS NULL
                 ORDER BY id LIMIT 1",
                params![repo, title, GATE_BODY],
                |row| row.get(0),
            )
            .optional()?
            .map(TicketId))
    }

    /// Write one issue's ticket and all it carries in one transaction, the
    /// gate tickets it needs made first (each parked `imported` for
    /// `gate_taker`). `None`, writing nothing, when the issue has a ticket.
    pub(crate) fn import_ticket(
        &self,
        imported: &ImportedTicket,
        gate_taker: &str,
    ) -> Result<Option<Ticket>, StoreError> {
        let tx = self.transaction()?;
        let repo = &imported.new.repo;
        if let Some(issue) = imported.new.github_issue
            && self.ticket_for_issue(repo, issue)?.is_some()
        {
            return Ok(None);
        }
        let mut blockers = Vec::new();
        for title in &imported.gates {
            let gate = match self.gate_ticket(repo, title)? {
                Some(gate) => gate,
                None => {
                    let gate = NewTicket {
                        github_issue: None,
                        repo: repo.clone(),
                        title: title.clone(),
                        body: GATE_BODY.to_string(),
                        kind: TicketKind::Task,
                        internal: true,
                        blocked_by: Vec::new(),
                        tier: Tier::default(),
                    };
                    let gate = self.insert_ticket(&gate, &imported.filed_by)?.id;
                    self.park_imported(gate, gate_taker, "A gate the import made.")?;
                    gate
                }
            };
            blockers.push(gate);
        }
        let mut holds = imported.holds.clone();
        for issue in &imported.blocked_by {
            match self.ticket_for_issue(repo, *issue)? {
                Some(blocker) => blockers.push(blocker),
                None => holds.push(Hold::Issue { issue: *issue }),
            }
        }
        let new = NewTicket {
            blocked_by: blockers,
            ..imported.new.clone()
        };
        let id = self
            .new_ticket_moved_by(Some(&imported.filed_by), &new, &imported.moved)?
            .id;
        self.carry_host_labels(id, &imported.moved.labels)?;
        for hold in &holds {
            let (kind, issue, until) = match hold {
                Hold::Date { until } => ("date", 0, Some(until.0)),
                Hold::Sighting => ("sighting", 0, None),
                Hold::Issue { issue } => ("issue", issue.0, None),
            };
            self.conn.execute(
                "INSERT OR IGNORE INTO holds (ticket_id, kind, issue, until, set_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id.0, kind, issue, until, self.now().0],
            )?;
        }
        for text in &imported.rulings {
            let decision = self.insert_decision(
                id,
                DecisionKind::Role,
                &text.text,
                None,
                Some(&text.author),
                None,
            )?;
            self.conn.execute(
                "UPDATE decisions SET ref = ?3, url = ?4 WHERE ticket_id = ?1 AND n = ?2",
                params![id.0, decision.n, text.reference, text.url],
            )?;
        }
        if let Some(note) = &imported.plan {
            self.conn.execute(
                "INSERT INTO ticket_notes (ticket_id, text, author, url, at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id.0, note.text, note.author, note.url, self.now().0],
            )?;
        }
        if let Some((taker, seen)) = &imported.park {
            self.park_imported(id, taker, seen)?;
        }
        self.set_from_labels(id, &imported.from_labels)?;
        let ticket = self.ticket(id)?;
        // The issue holds this text now: later, a difference between the
        // issue and what yard last published is an edit on GitHub, however
        // the ticket changed in yard before the next sync.
        if ticket.github_issue.is_some() {
            self.set_published(
                id,
                &super::Published {
                    title: ticket.title.clone(),
                    body: ticket.body.clone(),
                    labels: ticket.labels.clone(),
                    milestone: ticket.milestone.clone(),
                },
            )?;
        }
        tx.commit()?;
        Ok(Some(ticket))
    }

    /// Set what `from` gives on a ticket just made from an issue, each by
    /// its normal event with `by` [`IMPORT_BY`] and `why` naming the label
    /// (D-137-1). Labels are read once, when the ticket is made: nothing
    /// calls this on a ticket that already exists.
    pub(crate) fn set_from_labels(
        &self,
        id: TicketId,
        from: &FromLabels,
    ) -> Result<(), StoreError> {
        if let Some(label) = &from.low {
            self.set_priority(id, Priority::Low, IMPORT_BY, Some(&label_why(label)))?;
        }
        if let Some(label) = &from.fixes_main {
            self.set_fixes_main(id, true, IMPORT_BY, Some(&label_why(label)))?;
        }
        Ok(())
    }

    /// The note the import made from the ticket's plan comment, if any. It
    /// is not a decision: no reader of decisions lists it.
    pub(crate) fn ticket_note(&self, ticket: TicketId) -> Result<Option<TicketNote>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT text, author, url, at FROM ticket_notes WHERE ticket_id = ?1",
                params![ticket.0],
                |row| {
                    Ok(TicketNote {
                        text: row.get(0)?,
                        author: row.get(1)?,
                        url: row.get(2)?,
                        at: Timestamp(row.get(3)?),
                    })
                },
            )
            .optional()?)
    }

    /// Park `ticket` with reason `imported` for `taker`, inside the caller's
    /// transaction. It has not started, so the step is the claim.
    fn park_imported(&self, ticket: TicketId, taker: &str, seen: &str) -> Result<(), StoreError> {
        let payload = json!({
            "step": "claim", "reason": "imported", "seen": seen, "logs": [], "for": taker,
        });
        self.append_event(ticket, "parked", &payload)?;
        Ok(())
    }

    /// End every `issue` hold whose issue `closed` says has closed, asking
    /// once per repo and issue. Returns the tickets whose holds ended.
    pub(crate) fn end_issue_holds<E: From<StoreError>>(
        &self,
        mut closed: impl FnMut(&str, IssueNumber) -> Result<bool, E>,
    ) -> Result<Vec<TicketId>, E> {
        let named: Vec<(String, i64)> = self
            .conn
            .prepare(
                "SELECT DISTINCT tickets.repo, holds.issue FROM holds
                 JOIN tickets ON tickets.id = holds.ticket_id
                 WHERE holds.kind = 'issue' ORDER BY 1, 2",
            )
            .map_err(StoreError::from)?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(StoreError::from)?
            .collect::<Result<_, _>>()
            .map_err(StoreError::from)?;
        let mut ended = Vec::new();
        for (repo, issue) in named {
            if !closed(&repo, IssueNumber(issue))? {
                continue;
            }
            let tickets: Vec<i64> = self
                .conn
                .prepare(
                    "DELETE FROM holds WHERE kind = 'issue' AND issue = ?2
                       AND ticket_id IN (SELECT id FROM tickets WHERE repo = ?1)
                     RETURNING ticket_id",
                )
                .map_err(StoreError::from)?
                .query_map(params![repo, issue], |row| row.get(0))
                .map_err(StoreError::from)?
                .collect::<Result<_, _>>()
                .map_err(StoreError::from)?;
            ended.extend(tickets.into_iter().map(TicketId));
        }
        ended.sort();
        ended.dedup();
        Ok(ended)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{new_ticket, store};

    fn imported(issue: i64, reference: &str) -> ImportedTicket {
        ImportedTicket {
            new: NewTicket {
                github_issue: Some(IssueNumber(issue)),
                ..new_ticket("imported", &[])
            },
            moved: Moved::default(),
            filed_by: "surveyor".to_string(),
            holds: Vec::new(),
            blocked_by: Vec::new(),
            gates: Vec::new(),
            park: None,
            rulings: vec![ImportedText {
                text: format!("{reference} Do it this way."),
                author: "github:someone".to_string(),
                url: format!("https://example/{issue}"),
                reference: Some(reference.to_string()),
            }],
            plan: None,
            from_labels: FromLabels::default(),
        }
    }

    #[test]
    fn a_decision_is_found_by_its_ref_and_a_shared_ref_is_refused() {
        let (store, _) = store();
        let one = store
            .import_ticket(&imported(1, "D-7-1"), "surveyor")
            .unwrap()
            .unwrap();
        let found = store.decision_named("D-7-1").unwrap();
        assert_eq!(found.ticket, Some(one.id));
        assert_eq!(found.reference.as_deref(), Some("D-7-1"));
        assert_eq!(found.url.as_deref(), Some("https://example/1"));
        assert_eq!(store.decision_named(&found.name()).unwrap(), found);
        store
            .import_ticket(&imported(2, "D-7-1"), "surveyor")
            .unwrap()
            .unwrap();
        let error = store.decision_named("D-7-1").unwrap_err().to_string();
        assert!(
            error.contains("more than one")
                && error
                    .contains("D-1-1 on t-1 in example/widgets; D-2-1 on t-2 in example/widgets"),
            "{error}"
        );
        assert!(store.decision_named("D-9-9").is_err());
    }

    #[test]
    fn a_native_name_wins_over_another_decisions_ref() {
        let (store, _) = store();
        // t-1's decision D-1-1 has the ref D-2-1; t-2 has its own D-2-1.
        let one = store
            .import_ticket(&imported(1, "D-2-1"), "surveyor")
            .unwrap()
            .unwrap();
        let two = store
            .import_ticket(&imported(2, "D-9-9"), "surveyor")
            .unwrap()
            .unwrap();
        // Ruling D-70-8: the D- name always wins.
        let found = store.decision_named("D-2-1").unwrap();
        assert_eq!(found.ticket, Some(two.id));
        assert_eq!(found.reference.as_deref(), Some("D-9-9"));
        assert_eq!(store.decision_named("D-1-1").unwrap().ticket, Some(one.id));
        // t-2's ref still finds it, as no native name matches.
        assert_eq!(store.decision_named("D-9-9").unwrap(), found);
    }

    #[test]
    fn a_non_canonical_spelling_of_a_native_name_is_not_a_native_name() {
        let (store, _) = store();
        // t-1's decision has the ref D-02-1; t-2 has the native name D-2-1.
        let one = store
            .import_ticket(&imported(1, "D-02-1"), "surveyor")
            .unwrap()
            .unwrap();
        store
            .import_ticket(&imported(2, "D-9-9"), "surveyor")
            .unwrap()
            .unwrap();
        // D-02-1 is not the text D-2-1, so it finds its own ref.
        assert_eq!(store.decision_named("D-02-1").unwrap().ticket, Some(one.id));
    }

    #[test]
    fn an_imported_plan_is_a_note_and_no_decision() {
        let (store, _) = store();
        let mut ticket = imported(1, "D-7-1");
        ticket.plan = Some(ImportedText {
            text: "## Plan\nDo it.".to_string(),
            author: "github:planner".to_string(),
            url: "https://example/plan".to_string(),
            reference: None,
        });
        let made = store.import_ticket(&ticket, "surveyor").unwrap().unwrap();
        assert_eq!(store.decisions(made.id).unwrap().len(), 1);
        let note = store.ticket_note(made.id).unwrap().unwrap();
        assert_eq!(note.text, "## Plan\nDo it.");
        assert_eq!(note.author, "github:planner");
        assert_eq!(note.url, "https://example/plan");
    }

    #[test]
    fn an_issue_with_a_ticket_is_not_written_again() {
        let (store, _) = store();
        store
            .import_ticket(&imported(1, "D-7-1"), "surveyor")
            .unwrap()
            .unwrap();
        assert_eq!(
            store
                .import_ticket(&imported(1, "D-7-2"), "surveyor")
                .unwrap(),
            None
        );
        assert!(store.decision_named("D-7-2").is_err());
    }
}
