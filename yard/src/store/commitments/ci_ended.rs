//! `ticket:<id>:ci_ended`: CI has ended on the ticket's head
//! (`docs/design/roles.md`, section 2a). The conductor gives yard's verdict
//! here in the pass that decides it; the dispatcher fires the rest.
//!
//! Holds: the record of the verdicts given, per head and check set, the
//! firing of these commitments, and whether a ticket is held.
//!
//! Edit it for: what the `due` post says, and what is kept of a verdict.

use rusqlite::{OptionalExtension, named_params, params};

use super::{CommitmentState, Trigger, YARDD, text_of};
use crate::store::tickets::HELD;
use crate::store::{Store, StoreError};
use crate::values::ids::{CommitSha, TicketId};

/// How CI ended on a head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiEnd {
    pub(crate) head: CommitSha,
    /// The set is `draft_checks`, else `required_checks`.
    pub(crate) draft: bool,
    /// The set names no check.
    pub(crate) empty: bool,
    pub(crate) failed: Vec<String>,
    /// Failures main already has, which don't count as failed.
    pub(crate) on_main: Vec<String>,
}

impl CiEnd {
    /// The `due` post's line: the set, pass or fail, and what failed.
    pub(crate) fn line(&self) -> String {
        let set = match self.draft {
            true => "draft checks",
            false => "required checks",
        };
        let head = &self.head.0[..self.head.0.len().min(7)];
        let mut line = match self.failed.is_empty() {
            false => format!("{set} on {head}: fail: {}", self.failed.join(", ")),
            true if self.empty => {
                format!("{set} on {head}: there were no checks to wait for")
            }
            true => format!("{set} on {head}: pass"),
        };
        if !self.on_main.is_empty() {
            line.push_str(&format!(
                "; also failing on main: {}",
                self.on_main.join(", ")
            ));
        }
        line
    }
}

impl Store {
    /// Keep the verdict `end` on the ticket's head and fire every open
    /// `ci_ended` commitment on the ticket with it.
    pub(crate) fn end_ci(&self, ticket: TicketId, end: &CiEnd) -> Result<(), StoreError> {
        self.joined(|| {
            let line = end.line();
            self.conn.execute(
                "INSERT OR REPLACE INTO ci_ends (ticket_id, commit_sha, draft, outcome)
             VALUES (?1, ?2, ?3, ?4)",
                params![ticket.0, end.head.0, end.draft, line],
            )?;
            self.fire_ci_ends(ticket, &line)
        })
    }

    /// The line of the verdict yard gave on this head and set, if it did.
    pub(crate) fn ci_end(
        &self,
        ticket: TicketId,
        head: &CommitSha,
        draft: bool,
    ) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT outcome FROM ci_ends
                 WHERE ticket_id = ?1 AND commit_sha = ?2 AND draft = ?3",
                params![ticket.0, head.0, draft],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Fire every open `ci_ended` commitment on the ticket with `line`, and
    /// meet each merge hold that waits for it.
    pub(crate) fn fire_ci_ends(&self, ticket: TicketId, line: &str) -> Result<(), StoreError> {
        self.joined(|| {
            self.meet_merge_holds(&Trigger::CiEnded(ticket))?;
            for commitment in self.open_on(ticket)? {
                if matches!(Trigger::parse(&commitment.trigger), Ok(Trigger::CiEnded(_))) {
                    self.fire(&commitment, line, None)?;
                }
            }
            Ok(())
        })
    }

    /// Close as `met` every open `ci_ended` commitment on a ticket that
    /// merged before its checks ended, as its close would.
    pub(crate) fn meet_ci_ends(&self, ticket: TicketId) -> Result<(), StoreError> {
        self.joined(|| {
            for commitment in self.open_on(ticket)? {
                if matches!(Trigger::parse(&commitment.trigger), Ok(Trigger::CiEnded(_))) {
                    self.conn.execute(
                        "UPDATE commitments SET state = ?2, closed_at = ?3, closed_by = ?4,
                         closed_text = ?5
                     WHERE id = ?1",
                        params![
                            commitment.id,
                            text_of(CommitmentState::Met)?,
                            self.now().0,
                            YARDD,
                            format!("ticket merged before {}", commitment.trigger)
                        ],
                    )?;
                }
            }
            Ok(())
        })
    }

    /// The tickets with an open `ci_ended` commitment or a merge hold that
    /// waits for their CI.
    pub fn ci_waits(&self) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT ticket FROM commitments
             WHERE state = ?1 AND trigger LIKE 'ticket:%:ci_ended' ORDER BY ticket",
        )?;
        let rows = statement.query_map(params![text_of(CommitmentState::Open)?], |row| {
            row.get(0).map(TicketId)
        })?;
        let mut waits: Vec<TicketId> = rows.collect::<Result<_, _>>()?;
        for trigger in self.merge_hold_waits()? {
            if let Trigger::CiEnded(ticket) = trigger {
                waits.push(ticket);
            }
        }
        waits.sort_by_key(|ticket| ticket.0);
        waits.dedup();
        Ok(waits)
    }

    /// Whether a hold keeps the ticket from starting.
    pub(crate) fn held(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            &format!("SELECT {HELD} FROM tickets WHERE id = :id"),
            named_params! { ":id": ticket.0, ":now": self.now().0 },
            |row| row.get(0),
        )?)
    }
}
