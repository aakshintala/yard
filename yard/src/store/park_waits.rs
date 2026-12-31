//! A park kept parked behind another ticket (roles.md section 3, "How an
//! activation ends"; D-1174-1): `yard activation end --waiting-on <ticket>
//! --why <line>` records on the caller's park activation that the park
//! stays parked until that ticket merges or closes. A clean exit then ends
//! the activation `waiting`, and that ticket's `merge.done`, or its close,
//! wakes the role on the park again, as a `ticket:<id>:merged` commitment
//! wakes it. The wait is a column of the activation, never a blocker edge.
//!
//! Holds: the wait, its refusals, and the wake on the ticket's merge or
//! close.
//!
//! Edit it for: what a wait on a ticket may name, or what wakes it.

use rusqlite::params;
use serde::Serialize;

use super::lessons::SubjectKind;
use super::{ActivationState, Store, StoreError, Subject, TicketState};
use crate::values::ids::TicketId;

/// The longest `--why` taken, in bytes after trimming.
pub(crate) const WAIT_WHY_MAX_BYTES: usize = 200;

/// A wait on a ticket: the ticket that must merge or close, and why the
/// park waits on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct TicketWait {
    pub(crate) ticket: TicketId,
    pub(crate) why: String,
}

impl Store {
    /// Record on the caller's activation that its park stays parked until
    /// `ticket` merges or closes, for `why`. Refused outside a running
    /// activation, for a subject that is no park, for a park no longer
    /// parked, for the parked ticket itself, and for a ticket already
    /// merged or closed: the park is the role's to act on now (D-1174-1,
    /// 2). A second wait replaces the first.
    pub(crate) fn wait_on_ticket(
        &self,
        ticket: TicketId,
        why: &str,
    ) -> Result<TicketWait, StoreError> {
        let refuse = |text: String| Err(StoreError::Activation(text));
        let why = why.trim();
        if why.is_empty() || why.contains('\n') || why.len() > WAIT_WHY_MAX_BYTES {
            return refuse(format!(
                "--why is one line of 1 to {WAIT_WHY_MAX_BYTES} bytes: why the park waits on \
                 {ticket}"
            ));
        }
        let Some(id) = self.caller_activation() else {
            return refuse("yard activation end runs from an activation's token".to_string());
        };
        let tx = self.join()?;
        let row = self.activation(id)?;
        if row.state != ActivationState::Running {
            return refuse(format!("activation A-{id} is not running"));
        }
        let subject = row.subject()?;
        let (SubjectKind::Park, Some(seq), Some(parked)) = (subject.kind, subject.id, row.ticket)
        else {
            return refuse(format!(
                "--waiting-on <ticket> ends a park activation; A-{id} was woken on {}",
                row.subject
            ));
        };
        if parked == ticket {
            return refuse(format!(
                "{ticket} is the parked ticket itself: name the ticket whose merge the park \
                 waits on"
            ));
        }
        if !self.park_still_parked(parked, seq)? {
            return refuse(format!(
                "{parked}'s park was already unparked or closed: nothing waits on {ticket}"
            ));
        }
        let blocking = self.ticket(ticket)?;
        if blocking.state == TicketState::Closed || self.ticket_merged(ticket)? {
            return refuse(format!(
                "{ticket} is already merged or closed: act on {parked}'s park now (unpark it, \
                 answer it, or close it) instead of waiting"
            ));
        }
        self.conn.execute(
            "UPDATE activations SET wait_ticket = ?2, wait_why = ?3, declared = NULL,
                 declared_on = NULL, declared_why = NULL, declared_at = NULL, pass_post = NULL
             WHERE id = ?1",
            params![id, ticket.0, why],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(TicketWait {
            ticket,
            why: why.to_string(),
        })
    }

    /// Whether the park whose stop is event `seq` on `ticket` is still
    /// parked: the ticket is open and no `unparked` or `close.requested`
    /// came after the stop.
    pub(crate) fn park_still_parked(&self, ticket: TicketId, seq: i64) -> Result<bool, StoreError> {
        if self.ticket(ticket)?.state == TicketState::Closed {
            return Ok(false);
        }
        let released: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE ticket_id = ?1 AND seq > ?2
                            AND name IN ('unparked', 'close.requested'))",
            params![ticket.0, seq],
            |row| row.get(0),
        )?;
        Ok(!released)
    }

    fn ticket_merged(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE ticket_id = ?1 AND name = 'merge.done')",
            [ticket.0],
            |row| row.get(0),
        )?)
    }

    /// `ticket` merged or closed: queue the park activation of each role
    /// whose newest recorded wait on a park names it, while that park is
    /// still parked. A later activation on the park that recorded no wait
    /// (an unrelated post woke the role) leaves the wait standing; only a
    /// newer wait replaces it. The close after a merge wakes nothing more.
    /// For the caller's transaction: the merge's event append and the close
    /// call it.
    pub(super) fn wake_ticket_waits(&self, ticket: TicketId) -> Result<(), StoreError> {
        // A close after the merge wakes nothing more: the merge woke it.
        if self.ticket(ticket)?.state == TicketState::Closed && self.ticket_merged(ticket)? {
            return Ok(());
        }
        let mut statement = self.conn.prepare(
            "SELECT a.role, a.subject_id, a.ticket FROM activations a
             WHERE a.wait_ticket = ?1 AND a.subject_kind = 'park' AND a.ticket IS NOT NULL
               AND a.id = (SELECT MAX(b.id) FROM activations b
                           WHERE b.role = a.role AND b.subject_kind = 'park'
                             AND b.subject_id = a.subject_id AND b.wait_ticket IS NOT NULL)
             ORDER BY a.id",
        )?;
        let waits = statement
            .query_map([ticket.0], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    TicketId(row.get(2)?),
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        for (role, seq, parked) in waits {
            let Ok(seq) = seq.parse::<i64>() else {
                continue;
            };
            if self.park_still_parked(parked, seq)? {
                let subject = Subject::of(SubjectKind::Park, Some(seq));
                self.activate_on_fire(&role, subject, Some(parked))?;
            }
        }
        Ok(())
    }
}
