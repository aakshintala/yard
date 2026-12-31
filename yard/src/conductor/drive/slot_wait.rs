//! Recovery of jobs blocked by transient build-slot holds: a wait, not
//! an environment park. The per-ticket row survives steps, heads and restarts.

use super::*;

/// How a ticket's job starts, as to the build slot its last one waited for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SlotTurn {
    /// No job of the ticket waited for a slot.
    NotWaiting,
    /// A slot is free, on a host whose slot order this runner cannot read.
    Free,
    /// A slot is kept for the ticket.
    Kept,
}

impl Conductor<'_> {
    /// Recheck the recorded host on each pass. The ticket goes on when a
    /// slot is free there and the slot order gives it to the ticket; the
    /// slot is then kept for it (worker.md section 6). A slot that only
    /// changed hands is no reason. The wait ends once the job has started
    /// ([`Self::end_slot_wait`]), and neither resets the consecutive count:
    /// a command must claim a slot.
    /// A group's `member` is held only by a wait of its own kind of job: one
    /// waiting for a slot does not hold back the others.
    #[inline(never)]
    pub(super) fn continue_slot_wait(
        &self,
        step: Step,
        spec: &JobSpec,
        member: bool,
    ) -> Result<SlotTurn, Halt> {
        let Some(wait) = self.store.slot_wait(spec.ticket)? else {
            return Ok(SlotTurn::NotWaiting);
        };
        if wait.since_ms.is_none() {
            return Ok(SlotTurn::NotWaiting);
        }
        let Some(row) = self
            .store
            .jobs(spec.ticket)?
            .into_iter()
            .find(|row| row.key == wait.job)
        else {
            return Ok(SlotTurn::NotWaiting);
        };
        if member && row.kind != spec.kind {
            return Ok(SlotTurn::NotWaiting);
        }
        let Some((_, _, placed)) = self.store.job_placed(row.id)? else {
            return Ok(SlotTurn::NotWaiting);
        };
        // A ticket moved since that job waits where it is placed now.
        let records = self.store.lane_records(spec.ticket)?;
        let placed = crate::dispatcher::placed(&records).map_or(placed, str::to_string);
        let host = self.slot_wait_host(&row, placed)?;
        // Until registration restores the worker's holds, an apparently empty
        // host is not evidence that a slot is free.
        if wait.cause == "restoring" && !self.store.host_connected(&host)? {
            return Err(Halt::Wait(step, Wait::BuildSlot(host)));
        }
        let cap = self
            .store
            .effective_build_cap(&host)?
            .or(self.store.caps(&host)?.map(|caps| caps.builds))
            .or_else(|| {
                self.settings()
                    .config()
                    .hosts
                    .get(&host)
                    .map(|host| host.builds)
            });
        // A closed host (a deploy's drain, or a role's cap of 0) is not a
        // full one: the time spent at 0 is never held against the ticket.
        if cap == Some(0) {
            return Err(Halt::Wait(step, Wait::BuildSlot(host)));
        }
        let kept = match cap {
            Some(_) => self.jobs.keep_slot(&host, spec),
            None => None,
        };
        let turn = match kept {
            Some(true) => Some(SlotTurn::Kept),
            Some(false) => None,
            None => {
                let held = self.store.slot_holds(&host)?.len();
                let free = cap.map_or(held == 0, |cap| held < cap as usize);
                free.then_some(SlotTurn::Free)
            }
        };
        turn.ok_or(Halt::Wait(step, Wait::BuildSlot(host)))
    }

    /// The job of a ticket that waited for a build slot runs: the wait is
    /// over.
    pub(super) fn end_slot_wait(&self, ticket: TicketId, turn: SlotTurn) -> Result<(), Halt> {
        if turn != SlotTurn::NotWaiting {
            self.store.resume_slot_wait(self.held(ticket))?;
        }
        Ok(())
    }

    /// What a model job is told when a build slot is kept for it; `None` for
    /// any other job.
    #[inline(never)]
    pub(super) fn slot_kept_note(
        &self,
        spec: &JobSpec,
        turn: SlotTurn,
    ) -> Result<Option<String>, Halt> {
        if turn != SlotTurn::Kept || spec.kind == JobKind::Check {
            return Ok(None);
        }
        let text = self.settings().briefs().fill(SLOT_KEPT_BRIEF, &[]);
        let text = text.map_err(|message| PortError::Failed {
            port: "briefs",
            message,
        })?;
        Ok(Some(format!("\n\n{}\n", text.trim_end())))
    }

    fn slot_wait_host(&self, row: &Job, placed: String) -> Result<String, Halt> {
        Ok(if self.store.job_to_review_worker(row.id)? {
            crate::store::REVIEW_WORKER.to_string()
        } else {
            placed
        })
    }

    /// A matching timeout is evidence yardd recorded, not the job's prose.
    /// The caller has already queued the job end and its saved work.
    pub(super) fn blocked_on_slots(
        &self,
        step: Step,
        ticket: TicketId,
        job: JobId,
        _log: &str,
    ) -> Result<Option<Halt>, Halt> {
        let Some(host) = self.recorded_slot_wait(ticket, job)? else {
            return Ok(None);
        };
        self.store.begin_slot_wait(self.held(ticket))?;
        Ok(Some(Halt::Wait(step, Wait::BuildSlot(host))))
    }

    /// The host of the slot wait yardd recorded for `job`, when its cause
    /// is one a ticket waits out.
    pub(super) fn recorded_slot_wait(
        &self,
        ticket: TicketId,
        job: JobId,
    ) -> Result<Option<String>, Halt> {
        let Some(wait) = self.store.slot_wait(ticket)? else {
            return Ok(None);
        };
        let Some((row, _, placed)) = self.store.job_placed(job)? else {
            return Ok(None);
        };
        let host = self.slot_wait_host(&row, placed)?;
        if wait.job != row.key
            || !matches!(
                wait.cause.as_str(),
                "full"
                    | "spacing"
                    | "queued"
                    | "repo_full"
                    | "main_fix"
                    | "urgent"
                    | "marked"
                    | "restoring"
                    | "prepare"
            )
        {
            return Ok(None);
        }
        Ok(Some(host))
    }
}
