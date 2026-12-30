//! `yard ticket close` on a ticket nothing of whose work is on a host or on
//! GitHub: closed at once, in the command's transaction (t-830, D-830-1).
//!
//! Holds: `close_or_request` (`yard ticket close`: the request, and the close
//! in the same transaction when nothing is on a host or GitHub to save or
//! close; with `--into`, the target checked and a flake ticket's tests moved to
//! it), `CloseDone`, and `withdrawn_line`, the line a close with no merge
//! withdraws the owner's waiting questions with.
//!
//! Edit it for: What a close done in the command must find absent.

use rusqlite::params;
use serde_json::{Value, json};

use super::{EventRow, Store, StoreError, Ticket, TicketState};
use crate::values::ids::TicketId;

/// The line a question to the owner is withdrawn with when its ticket closes
/// with no merge (console-api.md, Kinds, `question`): "Withdrawn: t-<n>
/// closed: <reason>", the reason's first non-empty line, or "Withdrawn: t-<n>
/// closed" with no reason.
pub(crate) fn withdrawn_line(ticket: TicketId, reason: Option<&str>) -> String {
    let reason =
        reason.and_then(|reason| reason.lines().map(str::trim).find(|line| !line.is_empty()));
    match reason {
        Some(reason) => format!("Withdrawn: {ticket} closed: {reason}"),
        None => format!("Withdrawn: {ticket} closed"),
    }
}

/// What a close did.
#[derive(Debug)]
pub(crate) enum CloseDone {
    /// The ticket closed in the command's transaction: its `close.requested`
    /// row.
    Closed { row: EventRow },
    /// The close was asked for: the pass carries it out.
    Requested(EventRow),
}

impl Store {
    /// Close `id` with no merge, after `check`, which reads inside the same
    /// transaction; when it refuses, nothing is written.
    ///
    /// A ticket with nothing to save or close elsewhere closes at once: no
    /// job of it has not ended and no pass holds its claim, it was never
    /// placed on a host (so no worktree was ever made), never opened a PR or
    /// merged, and has no branch of its own (a moved ticket's PR). Its
    /// issue, if yard publishes one, is noted and closed by the next sync.
    /// Then the
    /// `close.requested`, the close and an `after_merge.done` are one
    /// transaction, and any claim is dropped. Any other ticket gets the
    /// request, as [`Store::request_close_checked`] writes it, and yardd's
    /// next pass runs the close steps.
    ///
    /// With `into`, `id` closes as covered by that open ticket of its repo,
    /// recorded as the close's `into` ([`Store::close_into`]).
    pub(crate) fn close_or_request(
        &self,
        id: TicketId,
        into: Option<TicketId>,
        name: &str,
        payload: &Value,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<CloseDone, StoreError> {
        let tx = self.join()?;
        check().map_err(|reason| StoreError::Refused { ticket: id, reason })?;
        let ticket = self.ticket(id)?;
        if ticket.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        let mut payload = payload.clone();
        if let Some(into) = into {
            self.refuse_target(&ticket, into)?;
            payload["into"] = json!(into);
        }
        let payload = &payload;
        // Placed, claimed, merged or with a PR: some of its work is on a
        // host or on GitHub. A live claim is a pass under way.
        let started = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM events
                 WHERE ticket_id = ?1
                   AND name IN ('placed', 'claim.done', 'open_pr.done', 'merge.done'))
             OR EXISTS (SELECT 1 FROM claims WHERE ticket_id = ?1 AND expires_at > ?2)",
            params![id.0, self.now().0],
            |row| row.get::<_, bool>(0),
        )?;
        // An issue yard would note is noted by the sync after the close:
        // `after_merge.done` says so with `note_owed`.
        let note_owed = ticket.github_issue.is_some() && !ticket.internal;
        let at_once = !started && ticket.branch.is_none() && self.unfinished_jobs(id)?.is_empty();
        let row = self.append_event(id, name, payload)?;
        if let Some(into) = into {
            self.close_into(id, into)?;
        }
        self.conn
            .execute("DELETE FROM claims WHERE ticket_id = ?1", [id.0])?;
        if !at_once {
            if let Some(tx) = tx {
                tx.commit()?;
            }
            return Ok(CloseDone::Requested(row));
        }
        // As the close steps finish a ticket: the close rule fires all but
        // the `closed` commitments, which `after_merge.done` fires.
        let unblocked = self.close(id)?;
        let reason = payload["reason"].as_str();
        self.withdraw_questions(id, &withdrawn_line(id, reason))?;
        self.fire_on_close(id, true)?;
        self.append_event(
            id,
            "after_merge.done",
            &json!({ "unblocked": unblocked, "note_owed": note_owed }),
        )?;
        self.fire_on_close(id, false)?;
        self.reopen_if_sighted_in_close(id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(CloseDone::Closed { row })
    }

    /// Refuse `into` as the ticket `ticket` closes into unless it is
    /// another open ticket of the same repo (identities.md, `ticket close`).
    fn refuse_target(&self, ticket: &Ticket, into: TicketId) -> Result<(), StoreError> {
        let target = self.ticket(into)?;
        let reason = if into == ticket.id {
            format!("{into} cannot close into itself")
        } else if target.state == TicketState::Closed {
            format!("{into} is closed: --into takes an open ticket")
        } else if target.repo != ticket.repo {
            format!(
                "{into} is of repo {}, not {}: --into takes a ticket of the same repo",
                target.repo, ticket.repo
            )
        } else {
            return Ok(());
        };
        Err(StoreError::Refused {
            ticket: ticket.id,
            reason,
        })
    }
}
