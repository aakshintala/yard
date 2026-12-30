//! Claims: who is working a ticket, and until when.
//!
//! Holds: `claim`, `claim_for_close` (the same claim, ignoring open blockers;
//! the conductor uses it only for a requested close), `renew_claim`,
//! `release_claim`, `Held` (the claim a write is made under), and repo merge
//! lock leases, turn order and recovery of unread merge checks.
//!
//! Edit it for: Leases, sweep path claims.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use super::{Store, StoreError, TicketState};
use crate::values::ids::{CommitSha, LockWatch, TicketId, Timestamp};
use crate::values::runner::JobKind;

/// Process-local turn order, shared by every connection to the same store.
#[derive(Default)]
pub(super) struct MergeWaiters {
    queues: HashMap<String, VecDeque<MergeWaiter>>,
    /// Each repo's main as a merge check last read it, and the last event
    /// when it was first seen to have moved, 0 before any move.
    mains: HashMap<String, (CommitSha, i64)>,
}

struct MergeWaiter {
    ticket: TicketId,
    had_claim: bool,
    event_seq: i64,
    /// It took the turn and has not asked since it gave it up, or lost it:
    /// it keeps its place, and is not waited for unless it has a check
    /// reserved which main has moved past.
    away: bool,
}

pub(super) fn merge_waiters(conn: &Connection, instance: u64) -> Arc<Mutex<MergeWaiters>> {
    static STORES: OnceLock<Mutex<HashMap<String, Weak<Mutex<MergeWaiters>>>>> = OnceLock::new();
    let key = match conn.path() {
        Some(path) if !path.is_empty() => path.to_string(),
        _ => format!("memory:{instance}"),
    };
    let mut stores = STORES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    stores.retain(|_, state| state.strong_count() != 0);
    if let Some(state) = stores.get(&key).and_then(Weak::upgrade) {
        return state;
    }
    let state = Arc::new(Mutex::new(MergeWaiters::default()));
    stores.insert(key, Arc::downgrade(&state));
    state
}

impl Store {
    /// Whether an enqueued ticket is still on the same merge visit.
    /// Claim generations change between passes; they do not define a turn.
    /// Nor does the start of a check, which each try at the merge step makes.
    fn merge_waiter_eligible(
        &self,
        waiter: &MergeWaiter,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let valid: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM tickets t WHERE t.id = ?1 AND t.state = 'open'
                AND NOT EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = t.id
                    AND e.seq > ?2 AND NOT (e.name = 'job.started' AND EXISTS (
                        SELECT 1 FROM jobs j WHERE j.id = json_extract(e.payload, '$.job')
                            AND j.kind = 'check'))
                    AND e.name IN ('merge.done', 'parked', 'spend.stopped', 'check.failed',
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
    fn merge_waiting_on_overlap(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE((SELECT name = 'merge.overlap_wait' FROM events
             WHERE ticket_id = ?1 AND name IN ('merge.overlap_wait', 'merge.overlap_done')
             ORDER BY seq DESC LIMIT 1), 0)",
            [ticket.0],
            |row| row.get(0),
        )?)
    }

    fn new_merge_waiter(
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
            away: false,
        })
    }
}

/// Whether the current opening has a pushed or adopted head.
pub(crate) fn blocker_allows_pass(events: &[super::EventRow]) -> bool {
    let start = events
        .iter()
        .rposition(|event| event.name == "ticket.reopened")
        .map_or(0, |at| at + 1);
    events[start..]
        .iter()
        .any(|event| event.name == "push.done" || event.name == "head.adopted")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Claim {
    pub(crate) ticket: TicketId,
    pub(crate) holder: String,
    pub(crate) claimed_at: Timestamp,
    /// The claim is live while the clock is before this.
    pub(crate) expires_at: Timestamp,
    /// The claim's generation: taken from a store-wide counter when the claim
    /// is made, never reused, so a later claim on the same ticket always has
    /// a different one.
    #[serde(rename = "gen")]
    pub(crate) generation: i64,
}

/// The claim a conductor writes under: the ticket, who holds it, and the
/// lease each write renews it for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Held<'a> {
    pub ticket: TicketId,
    pub holder: &'a str,
    pub lease: Duration,
}

fn renew(conn: &Connection, held: Held<'_>, now: Timestamp) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE claims SET expires_at = ?4
         WHERE ticket_id = ?1 AND holder = ?2 AND expires_at > ?3",
        params![held.ticket.0, held.holder, now.0, now.plus(held.lease).0],
    )?;
    Ok(changed == 1)
}

impl Store {
    /// The store with the hosts whose claims take only marked tickets: the
    /// ones [`Store::claim`] holds to identities.md section 3.
    pub fn with_only_marked(mut self, hosts: std::collections::BTreeSet<String>) -> Store {
        self.only_marked = hosts;
        self
    }

    /// [`Store::while_held`] for a caller outside the store: `write`, under
    /// the claim, in one transaction (a conductor's mark and move of a
    /// ticket, review-rounds.md section 2c).
    pub(crate) fn write_held<T>(
        &self,
        held: Held<'_>,
        write: impl FnOnce() -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.while_held(held, write)
    }

    /// Run `write` under the claim, as one transaction: renew `held`, then
    /// write. When the holder has no live claim the transaction fails with
    /// [`StoreError::ClaimLost`] before `write` runs, and nothing is written.
    /// `write` must not open a transaction of its own. A job end left by
    /// [`Store::end_job_with_next_write`] for the ticket is written in the
    /// same transaction.
    pub(super) fn while_held<T>(
        &self,
        held: Held<'_>,
        write: impl FnOnce() -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let tx = self.transaction()?;
        // A job end an earlier write wrote and rolled back is unwritten.
        self.ending.borrow_mut().written = false;
        // A ticket the owner stopped from the console takes no write from a
        // pass that began before the stop: it ends as one that lost its
        // claim, which no error count includes.
        if !renew(&tx, held, self.now())? || self.stopped_by_owner(held.ticket)? {
            return Err(StoreError::ClaimLost {
                ticket: held.ticket,
                holder: held.holder.to_string(),
            });
        }
        self.write_held_events(held.ticket)?;
        let written = write()?;
        let ending = self.write_job_end(held.ticket)?;
        tx.commit()?;
        self.drop_held_events(held.ticket);
        if ending {
            self.ending.borrow_mut().end = None;
        }
        self.ending.borrow_mut().written = false;
        Ok(written)
    }

    /// Claim a ticket for `lease`. Atomic: of two callers, one gets the claim
    /// and the other gets [`StoreError::AlreadyClaimed`]. It fails while any
    /// live claim exists, the caller's own included; a claim whose lease has
    /// run out is dead and is replaced. A closed ticket, or a blocked ticket
    /// with no pushed head and no job under way, cannot be claimed.
    pub fn claim(
        &self,
        ticket: TicketId,
        holder: &str,
        lease: Duration,
    ) -> Result<Claim, StoreError> {
        self.claim_ticket(ticket, holder, lease, true)
    }

    /// [`Store::claim`] for closing the ticket and nothing else: the same
    /// atomic claim, lease and single holder, but open blockers do not stop
    /// it. A ticket asked to close as a duplicate or won't-do needs its note
    /// and its close whatever its blockers are doing.
    pub fn claim_for_close(
        &self,
        ticket: TicketId,
        holder: &str,
        lease: Duration,
    ) -> Result<Claim, StoreError> {
        self.claim_ticket(ticket, holder, lease, false)
    }

    fn claim_ticket(
        &self,
        ticket: TicketId,
        holder: &str,
        lease: Duration,
        unblocked: bool,
    ) -> Result<Claim, StoreError> {
        let now = self.now();
        let tx = self.transaction()?;
        let row = self.ticket(ticket)?;
        if row.state == TicketState::Closed {
            return Err(StoreError::Closed(ticket));
        }
        if unblocked {
            // The host marks, read in this transaction: a mark set or
            // cleared after admission is seen here, and one set after this
            // commits waits for it (identities.md section 3).
            self.refuse_marked(&row, holder, false)?;
            if self.blocker_stops(ticket)? {
                let by = self.open_blockers(ticket)?;
                return Err(StoreError::Blocked { ticket, by });
            }
            // Only closing a ticket goes past a hold: a held ticket is not
            // worked, however the claim was asked for.
            if self.is_held_at(ticket, now)? {
                return Err(StoreError::Held(ticket));
            }
        }
        let live = tx
            .query_row(
                "SELECT holder, expires_at FROM claims WHERE ticket_id = ?1 AND expires_at > ?2",
                [ticket.0, now.0],
                |row| Ok((row.get(0)?, Timestamp(row.get(1)?))),
            )
            .optional()?;
        if let Some((holder, expires_at)) = live {
            return Err(StoreError::AlreadyClaimed {
                ticket,
                holder,
                expires_at,
            });
        }
        // A lapsed lease does not say a merge call has ended, so the claim
        // leaves its record (`merge_attempts`) alone: the pass clears it when
        // it ends, and a new run of yardd clears every one.
        let generation = tx.query_row(
            "UPDATE counters SET value = value + 1 WHERE name = 'claim_gen' RETURNING value",
            [],
            |row| row.get(0),
        )?;
        let claim = Claim {
            ticket,
            holder: holder.to_string(),
            claimed_at: now,
            expires_at: now.plus(lease),
            generation,
        };
        tx.execute(
            "INSERT OR REPLACE INTO claims
                 (ticket_id, holder, claimed_at, expires_at, gen, seen_seq)
             VALUES (?1, ?2, ?3, ?4, ?5, (SELECT COALESCE(MAX(seq), 0) FROM events))",
            params![
                ticket.0,
                claim.holder,
                claim.claimed_at.0,
                claim.expires_at.0,
                claim.generation
            ],
        )?;
        tx.commit()?;
        Ok(claim)
    }

    /// A recorded pushed head lets passes continue past an open blocker.
    pub(crate) fn blocker_allows_pass(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(blocker_allows_pass(&self.events(ticket)?))
    }

    /// Whether a job of the ticket, of `kind` or of any, was started and its
    /// end is not yet recorded: one still running, or ended and not read. A
    /// role's helper is none of the ticket's work.
    pub fn job_under_way(
        &self,
        ticket: TicketId,
        kind: Option<JobKind>,
    ) -> Result<bool, StoreError> {
        for job in self.unfinished_jobs(ticket)? {
            if job.kind != JobKind::Helper
                && kind.is_none_or(|kind| job.kind == kind)
                && (job.handle.is_some() || self.handoff(job.id)?.is_some())
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether an open blocker keeps every pass off the ticket. A job under
    /// way is let through to be read (worker.md section 6b).
    pub fn blocker_stops(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(!self.open_blockers(ticket)?.is_empty()
            && !self.blocker_allows_pass(ticket)?
            && !self.job_under_way(ticket, None)?)
    }

    /// The holder of the ticket's live claim, when it has one.
    pub fn live_holder(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT holder FROM claims WHERE ticket_id = ?1 AND expires_at > ?2",
                params![ticket.0, self.now().0],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// When the ticket's claim was taken, live or lapsed; `None` when it was
    /// never claimed. A renewal keeps the time; a claim taken anew after one
    /// lapsed has its own.
    pub(crate) fn claimed_at(
        &self,
        ticket: TicketId,
    ) -> Result<Option<crate::values::ids::Timestamp>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT claimed_at FROM claims WHERE ticket_id = ?1",
                [ticket.0],
                |row| row.get(0).map(crate::values::ids::Timestamp),
            )
            .optional()?)
    }

    /// Whether the ticket's latest stop, with no release after it, is the
    /// owner's Stop on the console: a `parked` with reason `stopped`. Read in
    /// the same transaction as the write it fences, so a write either lands
    /// before the stop commits or sees it.
    pub(crate) fn stopped_by_owner(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let last: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT name, payload FROM events
                 WHERE ticket_id = ?1
                   AND name IN ('parked', 'spend.stopped', 'unparked', 'close.requested')
                 ORDER BY seq DESC LIMIT 1",
                [ticket.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(last.is_some_and(|(name, payload)| {
            name == "parked"
                && serde_json::from_str::<serde_json::Value>(&payload)
                    .is_ok_and(|payload| payload["reason"] == "stopped")
        }))
    }

    /// Whether anyone holds a live claim on the ticket.
    pub fn is_claimed(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM claims WHERE ticket_id = ?1 AND expires_at > ?2)",
            params![ticket.0, self.now().0],
            |row| row.get(0),
        )?)
    }

    /// The generation of `ticket`'s live claim, if it has one.
    pub(crate) fn live_claim_gen(&self, ticket: TicketId) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT gen FROM claims WHERE ticket_id = ?1 AND expires_at > ?2",
                params![ticket.0, self.now().0],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Extend `holder`'s live claim to `lease` from now. Returns false, and
    /// changes nothing, when `holder` has no live claim on the ticket.
    pub(crate) fn renew_claim(
        &self,
        ticket: TicketId,
        holder: &str,
        lease: Duration,
    ) -> Result<bool, StoreError> {
        let held = Held {
            ticket,
            holder,
            lease,
        };
        Ok(renew(&self.conn, held, self.now())?)
    }

    /// Refuse work for `holder` on a ticket the host marks bar it from: the
    /// check of [`Store::claim`] and [`Store::renew_claim_for_work`].
    fn refuse_marked(
        &self,
        row: &super::Ticket,
        holder: &str,
        draining: bool,
    ) -> Result<(), StoreError> {
        let ticket = row.id;
        // A ticket roles work by hand is claimed by no pass, on any host
        // (parks.md, "Tickets no lane works").
        let bar = match holder.strip_prefix("run@") {
            _ if row.run_mark => super::run_bar(row),
            Some(host) => super::mark_bar(row, host, self.only_marked.contains(host), draining),
            None => row.host_mark.as_ref().map(|marked| {
                format!("{ticket} is marked for host {marked}: it is claimed only as run@{marked}")
            }),
        };
        match bar {
            Some(bar) => Err(StoreError::Refused {
                ticket,
                reason: format!("{ticket} not claimed: {bar}"),
            }),
            None => Ok(()),
        }
    }

    /// Whether an unmarked ticket under a live claim drains on its host: no
    /// mark was set or cleared since that claim was taken, so the host turning
    /// `only_marked` is the only change and bars no work already admitted
    /// (D-162-2). A mark changed after the claim bars it (identities.md
    /// section 3).
    pub(crate) fn drains(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let changed: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE ticket_id = ?1 AND name = ?2
                 AND seq > COALESCE((SELECT seen_seq FROM claims WHERE ticket_id = ?1), 0))",
            params![ticket.0, super::TICKET_MARKED],
            |row| row.get(0),
        )?;
        Ok(!changed)
    }

    /// [`Store::renew_claim`] for work: the host marks are read in the
    /// renewal's own transaction, so a mark set between admission and the
    /// pass's first renewal keeps a held ticket from running on a host it
    /// bars (identities.md section 3). A close renews with
    /// [`Store::renew_claim`], which they do not hold. A held unmarked
    /// ticket drains on a host that turned `only_marked` ([`Store::drains`]).
    pub(crate) fn renew_claim_for_work(
        &self,
        ticket: TicketId,
        holder: &str,
        lease: Duration,
    ) -> Result<bool, StoreError> {
        let tx = self.transaction()?;
        self.refuse_marked(&self.ticket(ticket)?, holder, self.drains(ticket)?)?;
        let held = Held {
            ticket,
            holder,
            lease,
        };
        let renewed = renew(&self.conn, held, self.now())?;
        tx.commit()?;
        Ok(renewed)
    }

    /// Extend `claim` to `lease` from now, only while it is still live and
    /// still the ticket's claim: the same holder and generation. False, and
    /// nothing changed, when it lapsed or another claim replaced it.
    pub(crate) fn renew_own_claim(
        &self,
        claim: &Claim,
        lease: Duration,
    ) -> Result<bool, StoreError> {
        let now = self.now();
        let changed = self.conn.execute(
            "UPDATE claims SET expires_at = ?5
             WHERE ticket_id = ?1 AND holder = ?2 AND gen = ?3 AND expires_at > ?4",
            params![
                claim.ticket.0,
                claim.holder,
                claim.generation,
                now.0,
                now.plus(lease).0
            ],
        )?;
        Ok(changed == 1)
    }

    /// Give up `claim`, matched on holder and generation: a later claim by the
    /// same or another holder stays.
    pub(crate) fn release_own_claim(&self, claim: &Claim) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM claims WHERE ticket_id = ?1 AND holder = ?2 AND gen = ?3",
            params![claim.ticket.0, claim.holder, claim.generation],
        )?;
        Ok(())
    }

    /// Give up `holder`'s claim. Does nothing when `holder` has none.
    pub fn release_claim(&self, ticket: TicketId, holder: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM claims WHERE ticket_id = ?1 AND holder = ?2",
            params![ticket.0, holder],
        )?;
        Ok(())
    }

    /// Take `repo`'s merge lock for `ticket`'s pass under `holder`, for
    /// `lease` (contracts.md, the merge step; t-473). Atomic, as a claim is:
    /// of two callers, one takes it. `None` when it is now this pass's;
    /// otherwise the ticket that holds it live. A lock whose lease ran out
    /// is dead and is replaced. A live lock is this pass's own only when the
    /// ticket and the holder both match: one host runs one pass per ticket,
    /// so a pass of the same holder finds the earlier one dead. The same
    /// ticket under another holder (its claim lapsed, and a pass on another
    /// host took over) may have its first pass inside a merge call still, so
    /// that lock stays held until its lease ends.
    pub fn take_merge_lock(
        &self,
        repo: &str,
        ticket: TicketId,
        holder: &str,
        lease: Duration,
    ) -> Result<Option<TicketId>, StoreError> {
        let now = self.now();
        let tx = self.transaction()?;
        let live: Option<i64> = tx
            .query_row(
                "SELECT ticket_id FROM merge_locks
                 WHERE repo = ?1 AND expires_at > ?2
                   AND NOT (ticket_id = ?3 AND holder = ?4)",
                params![repo, now.0, ticket.0, holder],
                |row| row.get(0),
            )
            .optional()?;
        // Re-entry by the existing holder retains the lease regardless of
        // queued tickets; it must not yield a merge already under way.
        let own: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM merge_locks WHERE repo = ?1 AND expires_at > ?2 AND ticket_id = ?3 AND holder = ?4)",
            params![repo, now.0, ticket.0, holder], |row| row.get(0),
        )?;
        if own {
            tx.execute(
                "UPDATE merge_locks SET expires_at = ?2 WHERE repo = ?1",
                params![repo, now.plus(lease).0],
            )?;
            tx.commit()?;
            return Ok(None);
        }
        let mut waiters = self
            .merge_waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let moved = waiters.mains.get(repo).map_or(0, |main| main.1);
        let queue = waiters.queues.entry(repo.to_string()).or_default();
        // Retain order while dropping tickets which have left this merge visit.
        let mut kept = VecDeque::new();
        while let Some(mut waiter) = queue.pop_front() {
            waiter.had_claim |= self.new_merge_waiter(waiter.ticket, now)?.had_claim;
            if self.merge_waiter_eligible(&waiter, now)? {
                kept.push_back(waiter);
            }
        }
        *queue = kept;
        // A live lock of this ticket under another holder keeps its lease, and
        // the ticket keeps its place should that end with no merge.
        if let Some(waiter) = queue.iter_mut().find(|waiter| waiter.ticket == ticket) {
            waiter.away = false;
        }
        if let Some(other) = live {
            if other != ticket.0 && !queue.iter().any(|waiter| waiter.ticket == ticket) {
                queue.push_back(self.new_merge_waiter(ticket, now)?);
            }
            return Ok(Some(TicketId(other)));
        }
        // An interrupted pass's check is still this repo's current turn.
        // Read it before admitting another waiter, even after its lease died.
        let recovering: Option<i64> = tx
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
        if let Some(other) = recovering
            && other != ticket.0
        {
            if !queue.iter().any(|waiter| waiter.ticket == ticket) {
                queue.push_back(self.new_merge_waiter(ticket, now)?);
            }
            return Ok(Some(TicketId(other)));
        }
        // Keep an expired waiter's place, but skip it until it has a live
        // lane again. Otherwise healthy lanes can all wait behind a ticket
        // that cannot get a lane (or whose worker is disconnected). One which
        // had the turn and gave it up is skipped likewise until it asks
        // again, and so is one whose reserved check waits for a build slot.
        // Once main moves, that check is stale and its ticket can act: it
        // takes the turn to start a new one.
        let merged = self.last_merge(repo)?.max(moved);
        let mut first = None;
        for waiter in &*queue {
            // One that gave its lane up, or waits for one, never holds the
            // turn: it keeps its place and takes it once it has a lane.
            let off_lane = self
                .open_wait(waiter.ticket)?
                .is_some_and(|open| !open.holds_lane);
            if off_lane || (waiter.had_claim && !self.is_claimed(waiter.ticket)?) {
                continue;
            }
            let cannot_act = waiter.ticket != ticket
                && match self.check_reserved_at(waiter.ticket)? {
                    Some(reserved) => reserved > merged,
                    None => waiter.away,
                };
            if !cannot_act {
                first = Some(waiter.ticket);
                break;
            }
        }
        if recovering != Some(ticket.0)
            && let Some(first) = first
            && first != ticket
        {
            if !queue.iter().any(|waiter| waiter.ticket == ticket) {
                queue.push_back(self.new_merge_waiter(ticket, now)?);
            }
            return Ok(Some(first));
        }
        let caller = self.new_merge_waiter(ticket, now)?;
        if ((caller.had_claim
            || queue
                .iter()
                .any(|waiter| waiter.ticket == ticket && waiter.had_claim))
            && !self.is_claimed(ticket)?)
            || self.merge_waiting_on_overlap(ticket)?
        {
            if !queue.iter().any(|waiter| waiter.ticket == ticket) {
                queue.push_back(caller);
            }
            return Ok(Some(ticket));
        }
        tx.execute(
            "INSERT OR REPLACE INTO merge_locks (repo, ticket_id, holder, expires_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![repo, ticket.0, holder, now.plus(lease).0],
        )?;
        tx.commit()?;
        // The turn's ticket keeps its place until it leaves the merge step.
        match queue.iter_mut().find(|waiter| waiter.ticket == ticket) {
            Some(waiter) => waiter.away = true,
            None => queue.push_back(MergeWaiter {
                away: true,
                ..self.new_merge_waiter(ticket, now)?
            }),
        }
        Ok(None)
    }

    /// Note `repo`'s main as a merge check just read it; whether it moved
    /// since the last read, by a yard merge or not. A move makes every check
    /// reserved before it stale.
    pub(crate) fn note_main_head(&self, repo: &str, head: &CommitSha) -> Result<bool, StoreError> {
        let seq = self
            .conn
            .query_row("SELECT COALESCE(MAX(seq), 0) FROM events", [], |row| {
                row.get(0)
            })?;
        let mut waiters = self
            .merge_waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let last = waiters.mains.get(repo);
        if last.is_some_and(|last| &last.0 == head) {
            return Ok(false);
        }
        let moved = last.is_some();
        let at = if moved { seq } else { 0 };
        waiters.mains.insert(repo.to_string(), (head.clone(), at));
        Ok(moved)
    }

    /// The event number of `repo`'s last merge, 0 before the first.
    fn last_merge(&self, repo: &str) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(e.seq), 0) FROM events e JOIN tickets t ON t.id = e.ticket_id
             WHERE e.name = 'merge.done' AND t.repo = ?1",
            [repo],
            |row| row.get(0),
        )?)
    }

    /// The event number of the start of `ticket`'s check which is reserved
    /// and has not started running, when it has one.
    fn check_reserved_at(&self, ticket: TicketId) -> Result<Option<i64>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT MAX(e.seq) FROM events e
               JOIN jobs j ON j.id = json_extract(e.payload, '$.job')
             WHERE e.ticket_id = ?1 AND e.name = 'job.started'
               AND j.kind = 'check' AND j.handle IS NULL AND j.ended_at IS NULL",
            [ticket.0],
            |row| row.get(0),
        )?)
    }

    /// Extend `ticket`'s live merge lock on `repo` to `lease` from now, as
    /// [`Store::renew_claim`] does a claim. False, and nothing changed, when
    /// its lease ran out or another ticket's lock replaced it.
    pub(crate) fn renew_merge_lock(
        &self,
        repo: &str,
        ticket: TicketId,
        holder: &str,
        lease: Duration,
    ) -> Result<bool, StoreError> {
        Ok(renew_merge_lock_on(
            &self.conn,
            repo,
            ticket,
            holder,
            self.now(),
            lease,
        )?)
    }

    /// Keep `ticket`'s merge lock on `repo` renewed from now until the
    /// returned keeper drops, at a third of `lease`, whatever the calling
    /// thread is doing meanwhile: a synchronous GitHub call or a long wait
    /// does not let the lease run out under a live holder (contracts.md, the
    /// merge step; t-473). The keeper writes through a connection of its
    /// own, so it needs a database file: `None` for a store in memory,
    /// whose holder renews by [`Store::renew_merge_lock`] alone. A keeper
    /// that finds the lock gone, cannot open its connection, or fails to
    /// write a renewal, stops at once and reports it by
    /// [`MergeLockKeeper::lost`], while most of the lease is still left: the
    /// holder aborts its merge call on it (D-473-3).
    pub(crate) fn keep_merge_lock(
        &self,
        repo: &str,
        ticket: TicketId,
        holder: &str,
        lease: Duration,
    ) -> Option<MergeLockKeeper> {
        let path = self
            .conn
            .path()
            .filter(|path| !path.is_empty())?
            .to_string();
        let clock = self.clock.clone();
        let (repo, holder) = (repo.to_string(), holder.to_string());
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let watch = LockWatch::new(clock.now().plus(lease));
        let keeping = watch.clone();
        let thread = std::thread::spawn(move || {
            let mut conn: Option<Connection> = None;
            while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
                stopped.recv_timeout(lease / 3)
            {
                let now = clock.now();
                // A connection that will not open, or a write that fails or
                // is blocked, ends the keeping now, not at the end of the
                // lease: the merge call in flight can be told to stop while
                // the lock is still the holder's.
                if conn.is_none() {
                    conn = Connection::open(&path)
                        .inspect(|conn| {
                            let _ = conn.busy_timeout(Duration::from_secs(5));
                        })
                        .inspect_err(|error| {
                            eprintln!("yardd: keeping {ticket}'s merge lock on {repo}: {error}")
                        })
                        .ok();
                }
                let renewed = conn
                    .as_ref()
                    .map(|conn| renew_merge_lock_on(conn, &repo, ticket, &holder, now, lease));
                if let Some(Err(error)) = &renewed {
                    eprintln!("yardd: renewing {ticket}'s merge lock on {repo}: {error}");
                }
                if !matches!(renewed, Some(Ok(true))) {
                    keeping.lose();
                    break;
                }
                keeping.extend(now.plus(lease));
            }
        });
        Some(MergeLockKeeper {
            watch,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    /// The ticket holding `repo`'s merge lock live, when one does.
    pub fn merge_lock_holder(&self, repo: &str) -> Result<Option<TicketId>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT ticket_id FROM merge_locks WHERE repo = ?1 AND expires_at > ?2",
                params![repo, self.now().0],
                |row| row.get(0).map(TicketId),
            )
            .optional()?)
    }

    /// When a ticket of `repo` last merged.
    /// Since when `repo` has had a ticket ready to merge: `now` when nothing
    /// is kept, and then kept, across restarts, until it is forgotten.
    pub(crate) fn merge_ready_since(
        &self,
        repo: &str,
        now: Timestamp,
    ) -> Result<Timestamp, StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO merge_ready (repo, since) VALUES (?1, ?2)",
            params![repo, now.0],
        )?;
        Ok(Timestamp(self.conn.query_row(
            "SELECT since FROM merge_ready WHERE repo = ?1",
            [repo],
            |row| row.get(0),
        )?))
    }

    /// Forget each repo's readiness that `keep` refuses.
    pub(crate) fn forget_merge_ready(&self, keep: impl Fn(&str) -> bool) -> Result<(), StoreError> {
        let repos = self
            .conn
            .prepare("SELECT repo FROM merge_ready")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        for repo in repos.iter().filter(|repo| !keep(repo)) {
            self.conn
                .execute("DELETE FROM merge_ready WHERE repo = ?1", [repo])?;
        }
        Ok(())
    }

    pub(crate) fn last_merge_at(&self, repo: &str) -> Result<Option<Timestamp>, StoreError> {
        let at: Option<i64> = self.conn.query_row(
            "SELECT MAX(e.at) FROM events e JOIN tickets t ON t.id = e.ticket_id
             WHERE e.name = 'merge.done' AND t.repo = ?1",
            params![repo],
            |row| row.get(0),
        )?;
        Ok(at.map(Timestamp))
    }

    /// Give up `ticket`'s merge lock on `repo`. Does nothing when another
    /// ticket's lock replaced it.
    pub fn release_merge_lock(
        &self,
        repo: &str,
        ticket: TicketId,
        holder: &str,
    ) -> Result<(), StoreError> {
        // Keep an expired marker for a check whose result has not been read.
        // It is recovery of this turn, not a new arrival behind the queue.
        if self.unfinished_job(ticket, JobKind::Check)?.is_some() {
            self.conn.execute(
                "UPDATE merge_locks SET expires_at = ?4
                 WHERE repo = ?1 AND ticket_id = ?2 AND holder = ?3",
                params![repo, ticket.0, holder, self.now().0],
            )?;
            return Ok(());
        }
        self.conn.execute(
            "DELETE FROM merge_locks WHERE repo = ?1 AND ticket_id = ?2 AND holder = ?3",
            params![repo, ticket.0, holder],
        )?;
        Ok(())
    }
}

/// The renewal [`Store::renew_merge_lock`] and a keeper both write.
fn renew_merge_lock_on(
    conn: &Connection,
    repo: &str,
    ticket: TicketId,
    holder: &str,
    now: Timestamp,
    lease: Duration,
) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE merge_locks SET expires_at = ?5
         WHERE repo = ?1 AND ticket_id = ?2 AND holder = ?3 AND expires_at > ?4",
        params![repo, ticket.0, holder, now.0, now.plus(lease).0],
    )?;
    Ok(changed == 1)
}

/// A thread that renews one merge lock until it drops
/// ([`Store::keep_merge_lock`]).
pub struct MergeLockKeeper {
    watch: Arc<LockWatch>,
    stop: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl MergeLockKeeper {
    /// True once the keeper has stopped for want of a renewal: the lock is
    /// gone, or the lease may run out under the holder.
    pub(crate) fn lost(&self) -> bool {
        self.watch.lost()
    }

    /// The watch [`MergeLockKeeper::lost`] reads, with the end of the lease
    /// the keeper last wrote, for a call that checks them before it sends
    /// (`GitHub::merge_unless_lost`).
    pub(crate) fn watch(&self) -> Arc<LockWatch> {
        self.watch.clone()
    }
}

impl Drop for MergeLockKeeper {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
#[path = "claim_merge_turns_tests.rs"]
mod merge_turn_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{store, ticket};

    #[test]
    fn waiter_joining_after_claim_expires_does_not_block_a_live_lane() {
        let (store, clock) = store();
        let holder = ticket(&store, "holder", &[]).id;
        let lapsed = ticket(&store, "lapsed", &[]).id;
        let next = ticket(&store, "next", &[]).id;
        let repo = "example/widgets";
        store.claim(lapsed, "old", Duration::from_secs(1)).unwrap();
        assert_eq!(
            store
                .take_merge_lock(repo, holder, "holder", LEASE)
                .unwrap(),
            None
        );
        clock.advance(Duration::from_secs(2));
        assert_eq!(
            store.take_merge_lock(repo, lapsed, "old", LEASE).unwrap(),
            Some(holder)
        );
        store.claim(next, "next", LEASE).unwrap();
        store.release_merge_lock(repo, holder, "holder").unwrap();
        assert_eq!(
            store.take_merge_lock(repo, next, "next", LEASE).unwrap(),
            None
        );
        // A dormant caller cannot award itself the otherwise free turn.
        store.release_merge_lock(repo, next, "next").unwrap();
        assert_eq!(
            store.take_merge_lock(repo, lapsed, "old", LEASE).unwrap(),
            Some(lapsed)
        );
        store.claim(lapsed, "new", LEASE).unwrap();
        assert_eq!(
            store.take_merge_lock(repo, next, "next", LEASE).unwrap(),
            Some(lapsed)
        );
        assert_eq!(
            store.take_merge_lock(repo, lapsed, "new", LEASE).unwrap(),
            None
        );
    }

    #[test]
    fn yielding_merge_turn_keeps_first_wait_place() {
        let (store, _) = store();
        let repo = "example/widgets";
        let holder = ticket(&store, "holder", &[]).id;
        let first = ticket(&store, "first", &[]).id;
        let other = ticket(&store, "other", &[]).id;
        let later = ticket(&store, "later", &[]).id;
        assert_eq!(
            store.take_merge_lock(repo, holder, "h", LEASE).unwrap(),
            None
        );
        assert_eq!(
            store.take_merge_lock(repo, first, "f", LEASE).unwrap(),
            Some(holder)
        );
        store.release_merge_lock(repo, holder, "h").unwrap();
        assert_eq!(
            store.take_merge_lock(repo, first, "f", LEASE).unwrap(),
            None
        );
        // The first ticket yields because its check cannot get a slot.
        store.release_merge_lock(repo, first, "f").unwrap();
        assert_eq!(
            store.take_merge_lock(repo, other, "o", LEASE).unwrap(),
            None
        );
        assert_eq!(
            store.take_merge_lock(repo, later, "l", LEASE).unwrap(),
            Some(other)
        );
        assert_eq!(
            store.take_merge_lock(repo, first, "f", LEASE).unwrap(),
            Some(other)
        );
        // The other ticket merges and moves main; first still arrived earlier.
        store.release_merge_lock(repo, other, "o").unwrap();
        assert_eq!(
            store.take_merge_lock(repo, later, "l", LEASE).unwrap(),
            Some(first)
        );
    }

    #[test]
    fn longest_merge_lock_waiter_goes_before_a_later_caller() {
        let (store, clock) = store();
        let holder = ticket(&store, "holder", &[]).id;
        let oldest = ticket(&store, "oldest", &[]).id;
        let later = ticket(&store, "later", &[]).id;
        store.claim(oldest, "b", LEASE).unwrap();
        store.claim(later, "c", LEASE).unwrap();
        let repo = "example/widgets";
        assert_eq!(
            store.take_merge_lock(repo, holder, "a", LEASE).unwrap(),
            None
        );
        assert_eq!(
            store.take_merge_lock(repo, oldest, "b", LEASE).unwrap(),
            Some(holder)
        );
        clock.advance(Duration::from_secs(1));
        assert_eq!(
            store.take_merge_lock(repo, later, "c", LEASE).unwrap(),
            Some(holder)
        );
        // A subsequent pass reclaims the lane. That is still the same
        // merge visit, not a new arrival behind the later ticket.
        store.release_claim(oldest, "b").unwrap();
        store.claim(oldest, "replacement", LEASE).unwrap();
        store.release_merge_lock(repo, holder, "a").unwrap();
        for _ in 0..3 {
            assert_eq!(
                store.take_merge_lock(repo, later, "c", LEASE).unwrap(),
                Some(oldest)
            );
        }
        assert_eq!(
            store
                .take_merge_lock(repo, oldest, "replacement", LEASE)
                .unwrap(),
            None
        );
        store
            .release_merge_lock(repo, oldest, "replacement")
            .unwrap();
        assert_eq!(
            store.take_merge_lock(repo, later, "c", LEASE).unwrap(),
            None
        );
    }

    #[test]
    fn a_held_or_lost_lane_waiter_does_not_block_the_next_ticket() {
        use crate::store::Hold;
        let (store, _) = store();
        let holder = ticket(&store, "holder", &[]).id;
        let held = ticket(&store, "held", &[]).id;
        let lost = ticket(&store, "lost", &[]).id;
        let merge_held = ticket(&store, "merge held", &[]).id;
        let blocked = ticket(&store, "blocked", &[]).id;
        let blocker = ticket(&store, "blocker", &[]).id;
        let next = ticket(&store, "next", &[]).id;
        let repo = "example/widgets";
        store.claim(lost, "lost-lane", LEASE).unwrap();
        store.claim(merge_held, "merge-held-lane", LEASE).unwrap();
        store.claim(blocked, "blocked-lane", LEASE).unwrap();
        assert_eq!(
            store.take_merge_lock(repo, holder, "a", LEASE).unwrap(),
            None
        );
        for (ticket, lane) in [
            (held, "b"),
            (lost, "lost-lane"),
            (merge_held, "merge-held-lane"),
            (blocked, "blocked-lane"),
            (next, "d"),
        ] {
            assert_eq!(
                store.take_merge_lock(repo, ticket, lane, LEASE).unwrap(),
                Some(holder)
            );
        }
        store.hold(held, &Hold::Sighting).unwrap();
        store.release_claim(lost, "lost-lane").unwrap();
        store
            .set_merge_hold(merge_held, true, "flywheel", Some("wait for approval"))
            .unwrap();
        store.block(blocked, blocker).unwrap();
        store.release_merge_lock(repo, holder, "a").unwrap();
        assert_eq!(store.take_merge_lock(repo, next, "d", LEASE).unwrap(), None);
        // Losing the lane skips its turn, but does not erase its place.
        store.claim(lost, "replacement", LEASE).unwrap();
        store.release_merge_lock(repo, next, "d").unwrap();
        assert_eq!(
            store.take_merge_lock(repo, next, "d", LEASE).unwrap(),
            Some(lost)
        );
        assert_eq!(
            store
                .take_merge_lock(repo, lost, "replacement", LEASE)
                .unwrap(),
            None
        );
    }

    #[test]
    fn a_waiter_sent_away_from_merge_does_not_block_the_next_ticket() {
        for event in [
            "ticket.placed",
            "review.asked_again",
            "wait_ci.rerun",
            "wait_ci.merged_main",
            "wait_ci.merged_main_before_rerun",
            "second_review.due",
            "close.requested",
            "merge.repair_started",
            "worktree.moved",
        ] {
            let (store, _) = store();
            let holder = ticket(&store, "holder", &[]).id;
            let oldest = ticket(&store, "oldest", &[]).id;
            let next = ticket(&store, "next", &[]).id;
            let repo = "example/widgets";
            store.claim(oldest, "b", LEASE).unwrap();
            assert_eq!(
                store.take_merge_lock(repo, holder, "a", LEASE).unwrap(),
                None
            );
            assert_eq!(
                store.take_merge_lock(repo, oldest, "b", LEASE).unwrap(),
                Some(holder)
            );
            store
                .append_event(oldest, event, &serde_json::json!({}))
                .unwrap();
            store.release_merge_lock(repo, holder, "a").unwrap();
            assert_eq!(
                store.take_merge_lock(repo, next, "c", LEASE).unwrap(),
                None,
                "{event}"
            );
        }
    }

    #[test]
    fn merge_waiters_are_shared_between_store_connections() {
        let dir = crate::store::testing::temp_path("yard-merge-waiters");
        std::fs::create_dir_all(&dir).unwrap();
        let clock = Arc::new(crate::values::clock::fake::FakeClock::new(Timestamp(1_000)));
        let first = Store::open(&dir.join("yard.db"), clock.clone()).unwrap();
        let second = Store::open(&dir.join("yard.db"), clock).unwrap();
        let holder = ticket(&first, "holder", &[]).id;
        let oldest = ticket(&first, "oldest", &[]).id;
        let later = ticket(&first, "later", &[]).id;
        let repo = "example/widgets";
        first.claim(oldest, "b", LEASE).unwrap();
        assert_eq!(
            first.take_merge_lock(repo, holder, "a", LEASE).unwrap(),
            None
        );
        assert_eq!(
            first.take_merge_lock(repo, oldest, "b", LEASE).unwrap(),
            Some(holder)
        );
        first.release_merge_lock(repo, holder, "a").unwrap();
        assert_eq!(
            second.take_merge_lock(repo, later, "c", LEASE).unwrap(),
            Some(oldest)
        );
        assert_eq!(
            first.take_merge_lock(repo, oldest, "b", LEASE).unwrap(),
            None
        );
        drop(first);
        drop(second);
        std::fs::remove_dir_all(dir).unwrap();
    }

    const LEASE: Duration = Duration::from_secs(60);

    /// t-473: a keeper renews the lock from its own thread while the
    /// holder's thread is busy (a synchronous call), so the lease outlasts
    /// the clock passing it many times over; once it drops, the lease ends
    /// the lock as before.
    #[test]
    fn a_merge_lock_keeper_renews_the_lease_while_the_holder_is_busy() {
        let dir = crate::store::testing::temp_path("yard-keeper");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clock =
            std::sync::Arc::new(crate::values::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&dir.join("yard.db"), clock.clone()).unwrap();
        let first = ticket(&store, "first", &[]).id;
        let second = ticket(&store, "second", &[]).id;
        let repo = "example/widgets";
        // A short lease, so the keeper ticks at once; the clock is the fake's.
        let lease = Duration::from_millis(300);
        assert_eq!(
            store.take_merge_lock(repo, first, "run@a", lease).unwrap(),
            None
        );
        let keeper = store.keep_merge_lock(repo, first, "run@a", lease).unwrap();

        let expires = || -> i64 {
            store
                .conn
                .query_row(
                    "SELECT expires_at FROM merge_locks WHERE repo = ?1",
                    [repo],
                    |row| row.get(0),
                )
                .unwrap()
        };
        for _ in 0..5 {
            // 200ms is inside the lease the keeper last wrote; wait for its
            // next write, which puts the end 300ms past the new time.
            clock.advance(Duration::from_millis(200));
            let want = store.now().0 + 250;
            let start = std::time::Instant::now();
            while expires() < want {
                assert!(start.elapsed() < Duration::from_secs(10), "no renewal");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        // A full second of fake time has passed, over three leases.
        assert_eq!(
            store.take_merge_lock(repo, second, "run@b", lease).unwrap(),
            Some(first)
        );

        drop(keeper);
        clock.advance(lease + Duration::from_millis(1));
        assert_eq!(
            store.take_merge_lock(repo, second, "run@b", lease).unwrap(),
            None
        );
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// t-473 (D-473-3): a keeper that cannot open its connection says so on
    /// its first tick, with the lease still whole, so a merge call in flight
    /// is told to stop before the lock can run out.
    #[test]
    fn a_merge_lock_keeper_that_cannot_renew_reports_the_lock_lost_at_once() {
        let dir = crate::store::testing::temp_path("yard-keeper-lost");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clock =
            std::sync::Arc::new(crate::values::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&dir.join("yard.db"), clock.clone()).unwrap();
        let first = ticket(&store, "first", &[]).id;
        let repo = "example/widgets";
        let lease = Duration::from_millis(300);
        assert_eq!(
            store.take_merge_lock(repo, first, "run@a", lease).unwrap(),
            None
        );
        // The directory goes: the store's open connection still works, a new
        // one cannot open. The fake clock never moves: the lease is whole.
        std::fs::remove_dir_all(&dir).unwrap();
        let keeper = store.keep_merge_lock(repo, first, "run@a", lease).unwrap();
        let start = std::time::Instant::now();
        while !keeper.lost() {
            assert!(start.elapsed() < Duration::from_secs(10), "never lost");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(keeper.watch().lost());
    }

    /// t-473: a ticket's second take under another holder (its claim lapsed
    /// and a pass elsewhere took over) does not displace the first pass's
    /// live lock, which may be inside a merge call.
    #[test]
    fn a_live_merge_lock_is_not_retaken_by_another_holder_of_the_same_ticket() {
        let (store, clock) = store();
        let first = ticket(&store, "first", &[]).id;
        let second = ticket(&store, "second", &[]).id;
        let repo = "example/widgets";
        assert_eq!(
            store.take_merge_lock(repo, first, "run@a", LEASE).unwrap(),
            None
        );
        // The same holder (a pass on that host finds the earlier one dead)
        // takes it again; another holder of the same ticket waits.
        assert_eq!(
            store.take_merge_lock(repo, first, "run@a", LEASE).unwrap(),
            None
        );
        assert_eq!(
            store.take_merge_lock(repo, first, "run@b", LEASE).unwrap(),
            Some(first)
        );
        // Its release by the second does nothing; a different ticket still waits.
        store.release_merge_lock(repo, first, "run@b").unwrap();
        assert_eq!(
            store.take_merge_lock(repo, second, "run@c", LEASE).unwrap(),
            Some(first)
        );
        // Once the lease ends with no merge, the former holder's new pass is
        // still ahead of the ticket which waited: it never left the merge step.
        clock.advance(LEASE + Duration::from_secs(1));
        assert_eq!(
            store.take_merge_lock(repo, second, "run@c", LEASE).unwrap(),
            Some(first)
        );
        assert_eq!(
            store.take_merge_lock(repo, first, "run@b", LEASE).unwrap(),
            None
        );
    }

    /// t-473: one ticket at a time holds a repo's merge lock; the lease
    /// frees a dead holder's, and two repos' locks are apart.
    #[test]
    fn a_merge_lock_is_one_tickets_per_repo_until_released_or_its_lease_ends() {
        let (store, clock) = store();
        let first = ticket(&store, "first", &[]).id;
        let second = ticket(&store, "second", &[]).id;
        let (repo, other) = ("example/widgets", "example/gadgets");

        assert_eq!(
            store.take_merge_lock(repo, first, "run@a", LEASE).unwrap(),
            None
        );
        // The second ticket waits on the first, in this repo only.
        assert_eq!(
            store.take_merge_lock(repo, second, "run@b", LEASE).unwrap(),
            Some(first)
        );
        assert_eq!(
            store
                .take_merge_lock(other, second, "run@b", LEASE)
                .unwrap(),
            None
        );
        // Renewed, the lock outlives its first lease.
        clock.advance(LEASE / 2);
        assert!(store.renew_merge_lock(repo, first, "run@a", LEASE).unwrap());
        assert!(
            !store
                .renew_merge_lock(repo, second, "run@b", LEASE)
                .unwrap()
        );
        clock.advance(LEASE / 2 + Duration::from_secs(1));
        assert_eq!(
            store.take_merge_lock(repo, second, "run@b", LEASE).unwrap(),
            Some(first)
        );
        // Released, the next ticket takes it.
        store.release_merge_lock(repo, first, "run@a").unwrap();
        assert_eq!(
            store.take_merge_lock(repo, second, "run@b", LEASE).unwrap(),
            None
        );
        // A holder that dies frees the lock when its lease ends, and finds
        // it gone when it comes back.
        clock.advance(LEASE + Duration::from_secs(1));
        assert!(
            !store
                .renew_merge_lock(repo, second, "run@b", LEASE)
                .unwrap()
        );
        assert_eq!(
            store.take_merge_lock(repo, first, "run@a", LEASE).unwrap(),
            None
        );
        // A late release by the dead holder leaves the new lock alone.
        store.release_merge_lock(repo, second, "run@b").unwrap();
        assert_eq!(
            store.take_merge_lock(repo, second, "run@b", LEASE).unwrap(),
            Some(first)
        );
    }

    /// identities.md section 3, D-162-1: the claim itself holds the host
    /// marks, in its own transaction, so a mark cleared or changed after
    /// admission is seen at the claim, and a close is not held to them.
    #[test]
    fn a_claim_is_refused_the_host_marks_as_they_stand_when_it_is_written() {
        let (store, _) = store();
        let store = store.with_only_marked(["mac".to_string()].into());
        let id = ticket(&store, "work", &[]).id;
        let refused = |holder: &str| match store.claim(id, holder, LEASE) {
            Err(StoreError::Refused { reason, .. }) => reason,
            other => panic!("{holder}: expected a refusal, got {other:?}"),
        };

        // Unmarked: the host that takes only marked tickets is refused, one
        // that takes any ticket is not.
        assert!(refused("run@mac").contains("mac takes only tickets marked host:mac"));
        store.claim(id, "run@box", LEASE).unwrap();
        store.release_claim(id, "run@box").unwrap();

        // Marked for mac: only mac's holder claims it.
        store.set_host_mark(id, Some("mac"), "surveyor").unwrap();
        assert!(refused("run@box").contains("marked for host mac, not box"));
        assert!(refused("someone").contains("claimed only as run@mac"));

        // Cleared between admission and the claim: refused.
        store.set_host_mark(id, None, "surveyor").unwrap();
        assert!(refused("run@mac").contains("takes only tickets marked"));
        // Moved to another host: refused.
        store.set_host_mark(id, Some("box"), "surveyor").unwrap();
        assert!(refused("run@mac").contains("marked for host box, not mac"));

        // Marked for mac and from inside the team: claimed. Outside: not.
        store.set_host_mark(id, Some("mac"), "surveyor").unwrap();
        store.claim(id, "run@mac", LEASE).unwrap();
        store.release_claim(id, "run@mac").unwrap();
        store
            .conn
            .execute("UPDATE tickets SET outside = 1", [])
            .unwrap();
        assert!(refused("run@mac").contains("came from outside the team"));
        // A close starts no work: it claims whatever the marks say.
        store.claim_for_close(id, "run@mac", LEASE).unwrap();
    }

    /// identities.md section 3: a held ticket marked for another host after
    /// admission is not renewed for work there; a close renews regardless.
    #[test]
    fn a_renewal_for_work_is_refused_a_mark_set_after_admission() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        store.claim(id, "run@box", LEASE).unwrap();
        assert!(store.renew_claim_for_work(id, "run@box", LEASE).unwrap());

        store.set_host_mark(id, Some("mac"), "surveyor").unwrap();
        match store.renew_claim_for_work(id, "run@box", LEASE) {
            Err(StoreError::Refused { reason, .. }) => {
                assert!(reason.contains("marked for host mac, not box"), "{reason}")
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
        assert!(store.renew_claim(id, "run@box", LEASE).unwrap());
    }

    /// D-162-2: a host that turns `only_marked` drains the unmarked ticket it
    /// holds, and a mark set then cleared while it runs ends that.
    #[test]
    fn a_held_unmarked_ticket_drains_on_a_host_that_turned_only_marked() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        store.claim(id, "run@mac", LEASE).unwrap();
        let store = store.with_only_marked(["mac".to_string()].into());

        // The renewal goes on; a new claim of another unmarked ticket does not.
        assert!(store.renew_claim_for_work(id, "run@mac", LEASE).unwrap());
        let other = ticket(&store, "other", &[]).id;
        assert!(matches!(
            store.claim(other, "run@mac", LEASE),
            Err(StoreError::Refused { .. })
        ));

        // A mark set and cleared while it runs: the host no longer takes it.
        store.set_host_mark(id, Some("mac"), "surveyor").unwrap();
        assert!(store.renew_claim_for_work(id, "run@mac", LEASE).unwrap());
        store.set_host_mark(id, None, "surveyor").unwrap();
        match store.renew_claim_for_work(id, "run@mac", LEASE) {
            Err(StoreError::Refused { reason, .. }) => {
                assert!(reason.contains("takes only tickets marked"), "{reason}")
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
        // A close renews regardless.
        assert!(store.renew_claim(id, "run@mac", LEASE).unwrap());
    }

    /// D-162-2: only a mark changed after the claim in force bars it. A mark
    /// set and cleared before an unmarked ticket was claimed is history: the
    /// host turning `only_marked` then drains it.
    #[test]
    fn a_mark_cleared_before_the_claim_does_not_stop_the_drain() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        store.set_host_mark(id, Some("mac"), "surveyor").unwrap();
        store.set_host_mark(id, None, "surveyor").unwrap();
        store.claim(id, "run@mac", LEASE).unwrap();
        let store = store.with_only_marked(["mac".to_string()].into());

        assert!(store.drains(id).unwrap());
        assert!(store.renew_claim_for_work(id, "run@mac", LEASE).unwrap());
        // A mark changed after the claim does bar it.
        store.set_host_mark(id, Some("mac"), "surveyor").unwrap();
        store.set_host_mark(id, None, "surveyor").unwrap();
        assert!(!store.drains(id).unwrap());
    }

    #[test]
    fn a_ticket_is_claimed_only_while_the_lease_runs() {
        let (store, clock) = store();
        let id = ticket(&store, "work", &[]).id;
        assert!(!store.is_claimed(id).unwrap());
        store.claim(id, "a", LEASE).unwrap();
        assert!(store.is_claimed(id).unwrap());
        clock.advance(LEASE);
        assert!(!store.is_claimed(id).unwrap());
    }

    #[test]
    fn a_live_claim_blocks_every_other_claim() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;

        let claim = store.claim(id, "lane-a", LEASE).unwrap();
        assert_eq!(claim.expires_at, Timestamp(61_000));

        for holder in ["lane-b", "lane-a"] {
            match store.claim(id, holder, LEASE) {
                Err(StoreError::AlreadyClaimed {
                    holder, expires_at, ..
                }) => {
                    assert_eq!(holder, "lane-a");
                    assert_eq!(expires_at, Timestamp(61_000));
                }
                other => panic!("expected AlreadyClaimed, got {other:?}"),
            }
        }
        assert_eq!(store.ready_list().unwrap(), Vec::new());
    }

    #[test]
    fn a_claim_with_one_millisecond_left_blocks_another_holder() {
        let (store, clock) = store();
        let id = ticket(&store, "work", &[]).id;
        store.claim(id, "lane-a", LEASE).unwrap();

        clock.advance(LEASE - Duration::from_millis(1));

        match store.claim(id, "lane-b", LEASE) {
            Err(StoreError::AlreadyClaimed { holder, .. }) => assert_eq!(holder, "lane-a"),
            other => panic!("expected AlreadyClaimed, got {other:?}"),
        }
    }

    #[test]
    fn an_expired_lease_frees_the_ticket() {
        let (store, clock) = store();
        let id = ticket(&store, "work", &[]).id;
        store.claim(id, "lane-a", LEASE).unwrap();

        clock.advance(LEASE);

        assert_eq!(store.ready_list().unwrap().len(), 1);
        assert!(!store.renew_claim(id, "lane-a", LEASE).unwrap());
        let claim = store.claim(id, "lane-b", LEASE).unwrap();
        assert_eq!(claim.holder, "lane-b");
    }

    #[test]
    fn renewing_extends_only_the_holders_own_claim() {
        let (store, clock) = store();
        let id = ticket(&store, "work", &[]).id;
        store.claim(id, "lane-a", LEASE).unwrap();

        clock.advance(Duration::from_secs(59));
        assert!(!store.renew_claim(id, "lane-b", LEASE).unwrap());
        assert!(store.renew_claim(id, "lane-a", LEASE).unwrap());

        clock.advance(Duration::from_secs(59));
        assert!(matches!(
            store.claim(id, "lane-b", LEASE),
            Err(StoreError::AlreadyClaimed { .. })
        ));
    }

    #[test]
    fn releasing_frees_the_ticket_for_the_holder_only() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        store.claim(id, "lane-a", LEASE).unwrap();

        store.release_claim(id, "lane-b").unwrap();
        assert!(store.claim(id, "lane-b", LEASE).is_err());

        store.release_claim(id, "lane-a").unwrap();
        assert!(store.claim(id, "lane-b", LEASE).is_ok());
    }

    #[test]
    fn a_claim_released_and_retaken_at_the_same_clock_reading_gets_a_new_gen() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let other = ticket(&store, "other", &[]).id;

        let first = store.claim(id, "lane-a", LEASE).unwrap();
        store.release_claim(id, "lane-a").unwrap();
        let second = store.claim(id, "lane-a", LEASE).unwrap();
        assert_eq!(first.claimed_at, second.claimed_at);
        assert!(second.generation > first.generation);

        // The counter is store-wide: another ticket's claim takes the next one.
        let third = store.claim(other, "lane-b", LEASE).unwrap();
        assert!(third.generation > second.generation);
        let stored: i64 = store
            .conn
            .query_row(
                "SELECT gen FROM claims WHERE ticket_id = ?1",
                [id.0],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, second.generation);
    }

    #[test]
    fn a_closed_blocked_or_missing_ticket_cannot_be_claimed() {
        let (store, _) = store();
        let base = ticket(&store, "base", &[]).id;
        let blocked = ticket(&store, "blocked", &[base]).id;

        assert!(matches!(
            store.claim(blocked, "lane-a", LEASE),
            Err(StoreError::Blocked { by, .. }) if by == vec![base]
        ));
        store.close_ticket(base).unwrap();
        assert!(matches!(
            store.claim(base, "lane-a", LEASE),
            Err(StoreError::Closed(_))
        ));
        assert!(matches!(
            store.claim(TicketId(9), "lane-a", LEASE),
            Err(StoreError::NoTicket(_))
        ));
        assert!(store.claim(blocked, "lane-a", LEASE).is_ok());
    }

    #[test]
    fn a_claim_for_close_ignores_blockers_and_is_otherwise_the_same_claim() {
        let (store, clock) = store();
        let base = ticket(&store, "base", &[]).id;
        let blocked = ticket(&store, "blocked", &[base]).id;

        let claim = store.claim_for_close(blocked, "lane-a", LEASE).unwrap();
        assert_eq!(claim.expires_at, Timestamp(61_000));
        for holder in ["lane-b", "lane-a"] {
            assert!(matches!(
                store.claim_for_close(blocked, holder, LEASE),
                Err(StoreError::AlreadyClaimed { .. })
            ));
        }

        clock.advance(LEASE);
        assert!(store.claim_for_close(blocked, "lane-b", LEASE).is_ok());

        store.close_ticket(blocked).unwrap();
        assert!(matches!(
            store.claim_for_close(blocked, "lane-a", LEASE),
            Err(StoreError::Closed(_))
        ));
    }
}
