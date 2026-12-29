//! Durable merge-visit order and snapshots of a check's predecessors.
//! Edit for queue identity, eligibility and restart persistence; lock leases live in claims.rs.

use super::{Store, StoreError, TicketState};
use crate::types::{TicketId, Timestamp};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Serialize, Deserialize)]
pub(super) struct MergeWaiter {
    pub(super) ticket: TicketId,
    pub(super) had_claim: bool,
    pub(super) event_seq: i64,
}

pub(super) fn save_merge_queue(
    conn: &Connection,
    repo: &str,
    queue: &VecDeque<MergeWaiter>,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO merge_queue (repo, waiters) VALUES (?1, ?2)
         ON CONFLICT(repo) DO UPDATE SET waiters = excluded.waiters",
        params![repo, serde_json::to_string(queue)?],
    )?;
    Ok(())
}

impl Store {
    pub(super) fn recovering_merge_turn(
        &self,
        repo: &str,
        now: Timestamp,
    ) -> Result<Option<i64>, StoreError> {
        let recovering: Option<i64> = self
            .conn
            .query_row(
                "SELECT l.ticket_id FROM merge_locks l JOIN tickets t ON t.id = l.ticket_id
             WHERE l.repo = ?1 AND t.state = 'open' AND EXISTS (
                 SELECT 1 FROM jobs j JOIN runs r ON r.id = j.run_id
                 WHERE r.ticket_id = l.ticket_id AND j.kind = 'check'
                   AND j.ended_at IS NULL AND j.handle IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM events e
                     WHERE e.ticket_id = l.ticket_id AND e.seq > COALESCE(
                       (SELECT MAX(s.seq) FROM events s WHERE s.ticket_id = l.ticket_id
                         AND s.name = 'job.started' AND json_extract(s.payload, '$.job') = j.id),
                       r.after_seq, 0)
                     AND e.name IN ('parked', 'spend.stopped', 'check.failed',
                       'push.done', 'head.adopted', 'ticket.closed', 'ticket.placed',
                       'review.asked_again', 'wait_ci.rerun', 'wait_ci.merged_main',
                       'wait_ci.merged_main_before_rerun', 'second_review.due',
                       'close.requested', 'merge.repair_started', 'worktree.moved')))",
                [repo],
                |row| row.get(0),
            )
            .optional()?;
        let recovering = match recovering.map(TicketId) {
            Some(id)
                if self.is_claimed(id)?
                    && !self.is_held_at(id, now)?
                    && self.merge_hold(id)?.is_none()
                    && self.open_blockers(id)?.is_empty()
                    && !self.stopped_by_owner(id)?
                    && !self.merge_waiting_on_overlap(id)? =>
            {
                Some(id.0)
            }
            _ => None,
        };
        Ok(recovering)
    }

    /// Ordered eligible merge visits ahead of `ticket`, each identified by
    /// its ticket and enqueue event sequence. A claim renewal does not change
    /// a visit. This snapshot grants no turn; callers must still take the lock.
    /// The active turn comes first, including an expired turn with an unread
    /// check; `take_merge_lock` remains the authority on its recovery.
    pub fn merge_predecessors(
        &self,
        repo: &str,
        ticket: TicketId,
    ) -> Result<Vec<(TicketId, i64)>, StoreError> {
        let current: Option<(i64, i64)> = self
            .conn
            .query_row(
                "SELECT ticket_id, visit_seq FROM merge_locks WHERE repo = ?1
             AND (expires_at > ?2 OR ticket_id = ?3)",
                params![
                    repo,
                    self.now().0,
                    self.recovering_merge_turn(repo, self.now())?
                ],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()?;
        if current.map(|(id, _)| id) == Some(ticket.0) {
            return Ok(Vec::new());
        }
        let now = self.now();
        let mut predecessors = Vec::new();
        if let Some((id, event_seq)) = current {
            let open = self.ticket(TicketId(id))?.state == TicketState::Open;
            if open
                && !self.is_held_at(TicketId(id), now)?
                && self.merge_hold(TicketId(id))?.is_none()
                && self.open_blockers(TicketId(id))?.is_empty()
                && !self.stopped_by_owner(TicketId(id))?
                && !self.merge_waiting_on_overlap(TicketId(id))?
            {
                predecessors.push((TicketId(id), event_seq));
            }
        }
        let queue = self.merge_queue(repo)?;
        {
            for waiter in &queue {
                if waiter.ticket == ticket {
                    break;
                }
                if Some(waiter.ticket.0) != current.map(|(id, _)| id)
                    && self.merge_waiter_eligible(waiter, now)?
                    && self.merge_waiter_ready(waiter)?
                {
                    predecessors.push((waiter.ticket, waiter.event_seq));
                }
            }
        }
        Ok(predecessors)
    }

    pub(super) fn merge_queue(&self, repo: &str) -> Result<VecDeque<MergeWaiter>, StoreError> {
        let saved: Option<String> = self
            .conn
            .query_row(
                "SELECT waiters FROM merge_queue WHERE repo = ?1",
                [repo],
                |row| row.get(0),
            )
            .optional()?;
        saved
            .map(|saved| serde_json::from_str(&saved).map_err(StoreError::Json))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    pub(super) fn merge_waiter_ready(&self, waiter: &MergeWaiter) -> Result<bool, StoreError> {
        if self
            .open_wait(waiter.ticket)?
            .is_some_and(|open| !open.holds_lane)
        {
            return Ok(false);
        }
        let unstarted: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM jobs j JOIN runs r ON r.id = j.run_id
             WHERE r.ticket_id = ?1 AND j.kind = 'check'
               AND j.ended_at IS NULL AND j.handle IS NULL)",
            [waiter.ticket.0],
            |row| row.get(0),
        )?;
        Ok((!waiter.had_claim || self.is_claimed(waiter.ticket)?) && !unstarted)
    }

    /// Whether an enqueued ticket is still on the same merge visit.
    /// Claim generations change between passes; they do not define a turn.
    pub(super) fn merge_waiter_eligible(
        &self,
        waiter: &MergeWaiter,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let valid: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM tickets t WHERE t.id = ?1 AND t.state = 'open'
                AND NOT EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = t.id
                    AND e.seq > ?2 AND e.name IN ('parked', 'spend.stopped', 'check.failed',
                        'job.started', 'push.done', 'head.adopted', 'ticket.closed',
                        'ticket.placed', 'review.asked_again', 'wait_ci.rerun',
                        'wait_ci.merged_main', 'wait_ci.merged_main_before_rerun',
                        'second_review.due', 'close.requested', 'merge.repair_started',
                        'worktree.moved'))) ",
            params![waiter.ticket.0, waiter.event_seq],
            |row| row.get(0),
        )?;
        Ok(valid
            && !self.is_held_at(waiter.ticket, now)?
            && self.merge_hold(waiter.ticket)?.is_none()
            && self.open_blockers(waiter.ticket)?.is_empty()
            && !self.stopped_by_owner(waiter.ticket)?
            && !self.merge_waiting_on_overlap(waiter.ticket)?)
    }

    /// The latest overlap event decides whether another merge must go first.
    pub(super) fn merge_waiting_on_overlap(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE((SELECT name = 'merge.overlap_wait' FROM events
             WHERE ticket_id = ?1 AND name IN ('merge.overlap_wait', 'merge.overlap_done')
             ORDER BY seq DESC LIMIT 1), 0)",
            [ticket.0],
            |row| row.get(0),
        )?)
    }

    pub(super) fn new_merge_waiter(
        &self,
        ticket: TicketId,
        _now: Timestamp,
    ) -> Result<MergeWaiter, StoreError> {
        // A released claim leaves no row; a lane's run still distinguishes
        // it from a caller which has never used claims at all.
        let had_claim: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM claims WHERE ticket_id = ?1)
                 OR EXISTS (SELECT 1 FROM runs WHERE ticket_id = ?1)",
            [ticket.0],
            |row| row.get(0),
        )?;
        let event_seq = self.conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM events WHERE ticket_id = ?1",
            [ticket.0],
            |row| row.get(0),
        )?;
        Ok(MergeWaiter {
            ticket,
            had_claim,
            event_seq,
        })
    }
}
