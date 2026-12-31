//! Closing a ticket: asking for a close, finishing one and what it unblocks.
//!
//! Holds: `close_requested`, `closed_saves_before`, `close_ticket`,
//! `close_returned`, `close_without_repo`, `request_close`,
//! `request_close_checked`, `finish_ticket` and the close writes they share.
//!
//! Edit it for: how a ticket closes and what a close writes or ends.

use rusqlite::params;
use serde_json::Value;

use super::super::{Claim, EventRow, Held, Store, StoreError, text};
use super::{RETURNED, TICKET_CLOSED, TICKET_RETURNED, TicketState};
use crate::values::ids::{TicketId, Timestamp};

impl Store {
    /// Open tickets with a `close.requested` and no `after_merge.done`
    /// after it (a ticket reopened after a `quiet` close has one before),
    /// blocked, parked or not. The close's own park (`after_merge`) or the
    /// owner's Stop after it ends the request; another park does not (t-895).
    /// The exception is a `workflow_edit` park at `after_merge` (the close's
    /// save holds a workflow change): it keeps the ticket out only while it
    /// is open, and its unpark leaves the close standing (parks.md 3b). Any
    /// other `after_merge` park, or a Stop, ends the request even once
    /// unparked, and so does a later one.
    pub fn close_requested(&self) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id FROM tickets
             WHERE state = ?1
               AND EXISTS (SELECT 1 FROM events c
                   WHERE c.ticket_id = tickets.id AND c.name = 'close.requested'
                     AND c.seq > COALESCE((SELECT MAX(seq) FROM events r
                         WHERE r.ticket_id = tickets.id AND r.name = 'ticket.reopened'), 0))
               AND NOT EXISTS (SELECT 1 FROM events d
                   WHERE d.ticket_id = tickets.id AND d.name = 'after_merge.done'
                     AND d.seq > (SELECT MAX(seq) FROM events
                         WHERE ticket_id = tickets.id AND name = 'close.requested'))
               AND NOT EXISTS (SELECT 1 FROM events p
                   WHERE p.ticket_id = tickets.id AND p.name = 'parked'
                     AND (
                       (json_extract(p.payload, '$.step') = 'after_merge'
                           AND json_extract(p.payload, '$.reason') IS NOT 'workflow_edit')
                       OR json_extract(p.payload, '$.reason') = 'stopped')
                     AND p.seq > (SELECT MAX(seq) FROM events
                         WHERE ticket_id = tickets.id AND name = 'close.requested'))
               AND NOT EXISTS (SELECT 1 FROM events p
                   WHERE p.ticket_id = tickets.id AND p.name = 'parked'
                     AND json_extract(p.payload, '$.step') = 'after_merge'
                     AND json_extract(p.payload, '$.reason') = 'workflow_edit'
                     AND p.seq > (SELECT MAX(seq) FROM events
                         WHERE ticket_id = tickets.id AND name = 'close.requested')
                     AND NOT EXISTS (SELECT 1 FROM events u
                         WHERE u.ticket_id = tickets.id AND u.name = 'unparked'
                           AND u.seq > p.seq))
             ORDER BY id",
        )?;
        let ids = statement
            .query_map(params![text(&TicketState::Open)?], |row| {
                Ok(TicketId(row.get(0)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(ids)
    }

    /// Closed tickets whose work a close saved to a ref, and whose latest
    /// close (`after_merge.done`) was before `before`, with the ref not
    /// deleted since its last save: yardd deletes these. The 30 days run
    /// from the close, not from the save, which can come days earlier, and
    /// from the latest close: a ticket reopened and closed again has the
    /// whole time again for the work it saved the second time.
    pub(crate) fn closed_saves_before(
        &self,
        before: Timestamp,
    ) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT tickets.id FROM tickets
             WHERE tickets.state = ?1
               AND EXISTS (SELECT 1 FROM events c
                   WHERE c.ticket_id = tickets.id AND c.name = 'after_merge.done'
                     AND c.at < ?2
                     AND c.seq = (SELECT MAX(seq) FROM events
                         WHERE ticket_id = tickets.id AND name = 'after_merge.done'))
               AND (SELECT MAX(seq) FROM events s
                    WHERE s.ticket_id = tickets.id AND s.name = 'close.saved')
                   > COALESCE((SELECT MAX(seq) FROM events d
                       WHERE d.ticket_id = tickets.id
                         AND d.name = 'close.saved_deleted'), 0)
             ORDER BY tickets.id",
        )?;
        let ids = statement
            .query_map(params![text(&TicketState::Closed)?, before.0], |row| {
                Ok(TicketId(row.get(0)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(ids)
    }

    /// Closes that crossed the retention boundary since `after`. A reopened
    /// ticket closed without another `after_merge.done` can wait for restart.
    pub fn closed_saves_between(
        &self,
        after: Timestamp,
        before: Timestamp,
    ) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT t.id FROM events c INDEXED BY events_close
             CROSS JOIN tickets t ON t.id = c.ticket_id
             WHERE c.name IN ('after_merge.done', 'close.requested')
               AND c.name = 'after_merge.done' AND c.at >= ?1 AND c.at < ?2
               AND t.state = 'closed'
               AND c.seq = (SELECT MAX(seq) FROM events WHERE ticket_id = t.id AND name = 'after_merge.done')
               AND (SELECT MAX(seq) FROM events WHERE ticket_id = t.id AND name = 'close.saved')
                   > COALESCE((SELECT MAX(seq) FROM events WHERE ticket_id = t.id AND name = 'close.saved_deleted'), 0)
             ORDER BY t.id"
        )?;
        let ids = statement
            .query_map(params![after.0, before.0], |row| Ok(TicketId(row.get(0)?)))?
            .collect::<Result<_, _>>()?;
        Ok(ids)
    }

    /// Recheck a failed deletion against the latest close and save.
    pub fn closed_save_due(&self, id: TicketId, before: Timestamp) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM tickets t WHERE t.id = ?1 AND t.state = 'closed'
               AND EXISTS (SELECT 1 FROM events c WHERE c.ticket_id = t.id
                   AND c.name = 'after_merge.done' AND c.at < ?2
                   AND c.seq = (SELECT MAX(seq) FROM events WHERE ticket_id = t.id AND name = 'after_merge.done'))
               AND (SELECT MAX(seq) FROM events WHERE ticket_id = t.id AND name = 'close.saved')
                   > COALESCE((SELECT MAX(seq) FROM events WHERE ticket_id = t.id AND name = 'close.saved_deleted'), 0))",
            params![id.0, before.0], |row| row.get(0),
        )?)
    }

    /// Close a ticket and return the open tickets this leaves with no open
    /// blocker. Closing a closed ticket changes nothing and returns the same.
    pub fn close_ticket(&self, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let tx = self.transaction()?;
        let unblocked = self.close(id)?;
        // No `after_merge.done` follows, so `closed` commitments fire too.
        self.fire_on_close(id, false)?;
        self.reopen_if_sighted_in_close(id)?;
        tx.commit()?;
        Ok(unblocked)
    }

    /// Close an open ticket sent back to the old tools, in one transaction:
    /// a `close.requested` with reason [`RETURNED`], which ends its park, a
    /// [`TICKET_RETURNED`] naming `why` and `label`, `claim` dropped and the
    /// ticket closed. `claim` must still be the ticket's live claim, matched
    /// on holder and generation, or this fails with [`StoreError::ClaimLost`]
    /// and writes nothing; another holder's claim is never deleted. None of the conductor's close steps run: the issue,
    /// the PR and the branch stay. Each question to the owner still waiting
    /// on the ticket is withdrawn in the same transaction. Returns the
    /// tickets this unblocks.
    pub(crate) fn close_returned(
        &self,
        id: TicketId,
        claim: &Claim,
        by: &str,
        why: &str,
        label: &str,
    ) -> Result<Vec<TicketId>, StoreError> {
        let tx = self.transaction()?;
        if self.ticket(id)?.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        let own = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM claims
             WHERE ticket_id = ?1 AND holder = ?2 AND gen = ?3 AND expires_at > ?4)",
            params![id.0, claim.holder, claim.generation, self.now().0],
            |row| row.get::<_, bool>(0),
        )?;
        if claim.ticket != id || !own {
            return Err(StoreError::ClaimLost {
                ticket: id,
                holder: claim.holder.clone(),
            });
        }
        let close = serde_json::json!({ "reason": RETURNED, "by": by });
        self.append_event(id, "close.requested", &close)?;
        let returned = serde_json::json!({ "by": by, "why": why, "label": label });
        self.append_event(id, TICKET_RETURNED, &returned)?;
        tx.execute(
            "DELETE FROM claims WHERE ticket_id = ?1 AND holder = ?2 AND gen = ?3",
            params![id.0, claim.holder, claim.generation],
        )?;
        let unblocked = self.close(id)?;
        // A return is a close with no merge: the questions to the owner still
        // waiting on the ticket are withdrawn with it (console-api.md, Kinds,
        // `question`). A ticket that merged but was left open by an unfinished
        // after-merge step keeps them, as a merged close does.
        let merged = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE ticket_id = ?1 AND name = 'merge.done'
             AND seq > COALESCE((SELECT MAX(seq) FROM events
                 WHERE ticket_id = ?1 AND name = 'ticket.reopened'), 0))",
            params![id.0],
            |row| row.get::<_, bool>(0),
        )?;
        if !merged {
            self.withdraw_questions(id, &super::super::withdrawn_line(id, Some(why)))?;
        }
        self.fire_on_close(id, false)?;
        tx.commit()?;
        Ok(unblocked)
    }

    /// Close an open ticket whose requested close is pending and whose repo
    /// the config no longer names (t-1776). Writes what a close at once
    /// writes, with no note owed on the issue: nothing of the repo is touched,
    /// so the worktree, branch, PR and issue stay as they are. The caller ends
    /// the ticket's unfinished jobs first. Returns the tickets this unblocks.
    pub(crate) fn close_without_repo(&self, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let tx = self.transaction()?;
        let reason = self
            .events(id)?
            .iter()
            .rev()
            .find(|row| row.name == "close.requested")
            .and_then(|row| row.payload["reason"].as_str().map(str::to_string));
        let unblocked = self.close(id)?;
        let merged: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE ticket_id = ?1 AND name = 'merge.done'
             AND seq > COALESCE((SELECT MAX(seq) FROM events
                 WHERE ticket_id = ?1 AND name = 'ticket.reopened'), 0))",
            [id.0],
            |row| row.get(0),
        )?;
        if !merged {
            self.withdraw_questions(id, &super::super::withdrawn_line(id, reason.as_deref()))?;
        }
        self.fire_on_close(id, true)?;
        self.append_event(
            id,
            "after_merge.done",
            &serde_json::json!({ "unblocked": unblocked, "note_owed": false }),
        )?;
        self.fire_on_close(id, false)?;
        self.reopen_if_sighted_in_close(id)?;
        tx.commit()?;
        Ok(unblocked)
    }

    /// Ask for an open ticket to close with no merge: append the
    /// `close.requested` event `name`/`payload` and drop any claim, in one
    /// transaction. The holder's next fenced write fails with
    /// [`StoreError::ClaimLost`], so its pass stops; the next pass runs the
    /// after-merge step, which stops the ticket's unfinished job before it
    /// removes anything, then publishes the note and closes the ticket. The
    /// old holder's pass and the closing pass never run at once on one host:
    /// each holds the ticket's pass lock (see `Conductor::run`).
    pub fn request_close(
        &self,
        id: TicketId,
        name: &str,
        payload: &Value,
    ) -> Result<EventRow, StoreError> {
        self.request_close_checked(id, name, payload, || Ok(()))
    }

    /// [`Store::request_close`] after `check`, which reads inside the same
    /// transaction; when it refuses, nothing is written.
    pub fn request_close_checked(
        &self,
        id: TicketId,
        name: &str,
        payload: &Value,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<EventRow, StoreError> {
        let tx = self.transaction()?;
        check().map_err(|reason| StoreError::Refused { ticket: id, reason })?;
        if self.ticket(id)?.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        let row = self.append_event(id, name, payload)?;
        tx.execute("DELETE FROM claims WHERE ticket_id = ?1", [id.0])?;
        tx.commit()?;
        Ok(row)
    }

    /// Finish a merged ticket: close it, append the event `event` builds from
    /// the tickets this unblocks, and release the claim. One transaction under
    /// the claim, so a closed ticket always has its event. A close with no
    /// merge gives `withdrawn`, the line each question to the owner on the
    /// ticket still waiting is withdrawn with in the same transaction
    /// ([`Store::withdraw_questions`]); a merged ticket gives none, so its
    /// post-merge checks stay (console-api.md, Kinds, `question`).
    pub(crate) fn finish_ticket(
        &self,
        held: Held<'_>,
        withdrawn: Option<&str>,
        event: impl FnOnce(&[TicketId]) -> Result<(String, Value), serde_json::Error>,
    ) -> Result<Vec<TicketId>, StoreError> {
        self.while_held(held, || {
            let unblocked = self.close(held.ticket)?;
            if let Some(text) = withdrawn {
                self.withdraw_questions(held.ticket, text)?;
            }
            // The close rule fires all but the `closed` commitments, which
            // `after_merge.done` fires; any it leaves open fire after it.
            self.fire_on_close(held.ticket, true)?;
            let (name, payload) = event(&unblocked)?;
            self.append_event(held.ticket, &name, &payload)?;
            self.fire_on_close(held.ticket, false)?;
            self.release_claim(held.ticket, held.holder)?;
            self.reopen_if_sighted_in_close(held.ticket)?;
            Ok(unblocked)
        })
    }

    /// The writes of [`Store::close_ticket`], for a caller's transaction.
    pub(in crate::store) fn close(&self, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let open = text(&TicketState::Open)?;
        let tx = &self.conn;
        let changed = tx.execute(
            "UPDATE tickets SET state = ?2 WHERE id = ?1",
            params![id.0, text(&TicketState::Closed)?],
        )?;
        if changed == 0 {
            return Err(StoreError::NoTicket(id));
        }
        // Where a flake ticket's close falls among the events: its later
        // sightings count from here (`file_seen_before`).
        if self
            .ticket(id)?
            .title
            .starts_with(super::super::FLAKY_TITLE)
        {
            self.append_event(id, TICKET_CLOSED, &serde_json::json!({}))?;
        }
        // The `fixes_main` mark ends with the ticket (order.md, section 4).
        tx.execute(
            "UPDATE tickets SET fixes_main_by = NULL, fixes_main_why = NULL, fixes_main_at = NULL
             WHERE id = ?1",
            [id.0],
        )?;
        // So does a merge hold (move.md, section 3).
        tx.execute("DELETE FROM merge_holds WHERE ticket_id = ?1", [id.0])?;
        tx.execute("DELETE FROM merge_attempts WHERE ticket_id = ?1", [id.0])?;
        // A ticket that ends parked (a settled round-limit park merges with
        // no `unparked`) has no park left to take.
        self.close_park(id, "closed: the ticket closed")?;
        self.end_open_wait(id)?;
        self.end_blocks_of(id)?;
        let unblocked = {
            let mut statement = tx.prepare(
                "SELECT deps.ticket_id FROM deps
                 JOIN tickets blocked ON blocked.id = deps.ticket_id
                 WHERE deps.blocked_by = ?1 AND blocked.state = ?2
                   AND NOT EXISTS (
                       SELECT 1 FROM deps other
                       JOIN tickets blocker ON blocker.id = other.blocked_by
                       WHERE other.ticket_id = deps.ticket_id AND blocker.state = ?2)
                 ORDER BY deps.ticket_id",
            )?;
            statement
                .query_map(params![id.0, open], |row| row.get(0).map(TicketId))?
                .collect::<Result<_, _>>()?
        };
        Ok(unblocked)
    }
}
