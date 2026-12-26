//! Recovery of jobs blocked by transient build-slot holds: a bounded wait, not
//! an environment park. The per-ticket row survives steps, heads and restarts.

use super::*;

impl Conductor<'_> {
    /// Recheck the recorded host on each pass. The ticket goes on when a
    /// slot is free or has changed hands since the wait began, for it has no
    /// place in the slot queue until its job runs. Neither resets the
    /// consecutive count: a command must claim a slot.
    pub(super) fn continue_slot_wait(&self, step: Step, spec: &JobSpec) -> Result<(), Halt> {
        let Some(wait) = self.store.slot_wait(spec.ticket)? else {
            return Ok(());
        };
        let Some(since) = wait.since_ms else {
            return Ok(());
        };
        let Some(row) = self
            .store
            .jobs(spec.ticket)?
            .into_iter()
            .find(|row| row.key == wait.job)
        else {
            return Ok(());
        };
        let Some((_, _, placed)) = self.store.job_placed(row.id)? else {
            return Ok(());
        };
        let host = self.slot_wait_host(&row, placed)?;
        // Until registration restores the worker's holds, an apparently empty
        // host is not evidence that a slot is free.
        if wait.cause == "restoring" && !self.store.host_connected(&host)? {
            if self.store.now().0.saturating_sub(since) >= 2 * 60 * 60 * 1_000 {
                return Err(self.slot_wait_park(
                    step,
                    &host,
                    "worker has not registered for two hours",
                    row.log,
                )?);
            }
            return Err(Halt::Wait(step, Wait::BuildSlot(host)));
        }
        if wait.count >= 3 {
            return Err(self.slot_wait_park(
                step,
                &host,
                "three consecutive full build-slot waits",
                row.log,
            )?);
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
        // With no cap known anywhere there is no slot to wait out or take.
        let mut unstarted = false;
        if let Some(cap) = cap {
            let holds = self.store.slot_holds(&host)?;
            let turned_over = holds
                .iter()
                .any(|hold| hold.started_ms.is_some_and(|at| at > since));
            if holds.len() < cap as usize || turned_over {
                self.store.resume_slot_wait(self.held(spec.ticket))?;
                return Ok(());
            }
            // A slot granted and not yet claimed has no command to date: a
            // later pass sees when it started.
            unstarted = holds.iter().any(|hold| hold.started_ms.is_none());
        }
        if !unstarted && self.store.now().0.saturating_sub(since) >= 2 * 60 * 60 * 1_000 {
            return Err(self.slot_wait_park(
                step,
                &host,
                "no free build slot for two hours",
                row.log,
            )?);
        }
        Err(Halt::Wait(step, Wait::BuildSlot(host)))
    }

    fn slot_wait_host(&self, row: &Job, placed: String) -> Result<String, Halt> {
        Ok(if self.store.job_to_review_worker(row.id)? {
            crate::store::REVIEW_WORKER.to_string()
        } else {
            placed
        })
    }

    fn slot_wait_park(
        &self,
        step: Step,
        host: &str,
        why: &str,
        log: Option<String>,
    ) -> Result<Halt, Halt> {
        let now = self.store.now().0;
        let holds = self.store.slot_holds(host)?;
        let holders: Vec<_> = holds
            .iter()
            .map(|hold| {
                let ticket = hold
                    .ticket
                    .map_or_else(|| "no ticket".to_string(), |id| TicketId(id).to_string());
                let age = hold.started_ms.map_or_else(
                    || "age unknown (not yet claimed)".to_string(),
                    |at| format!("age {} s", now.saturating_sub(at).max(0) / 1_000),
                );
                format!("slot {}: {ticket}, {}, {age}", hold.slot, hold.key)
            })
            .collect();
        let holders = if holders.is_empty() {
            "none currently held".to_string()
        } else {
            holders.join("; ")
        };
        Ok(Halt::Park(ParkReport {
            step,
            reason: ParkReason::Environment,
            seen: format!("{why} on {host}; build slot holders: {holders}"),
            logs: log.into_iter().collect(),
        }))
    }

    /// A matching timeout is evidence yardd recorded, not the job's prose.
    /// The caller has already queued the job end and its saved work.
    pub(super) fn blocked_on_slots(
        &self,
        step: Step,
        ticket: TicketId,
        job: JobId,
        log: &str,
    ) -> Result<Option<Halt>, Halt> {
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
                "full" | "spacing" | "queued" | "repo_full" | "main_fix" | "marked" | "restoring"
            )
        {
            return Ok(None);
        }
        self.store.begin_slot_wait(self.held(ticket))?;
        if wait.cause != "restoring" && wait.count >= 2 {
            return Ok(Some(self.slot_wait_park(
                step,
                &host,
                "three consecutive full build-slot waits",
                Some(log.to_string()),
            )?));
        }
        Ok(Some(Halt::Wait(step, Wait::BuildSlot(host))))
    }
}
