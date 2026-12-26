//! Deadline for a restoring build-slot wait whose worker cannot admit a pass.

use super::*;

impl Dispatcher {
    /// Park expired waits without starting work on a disconnected worker.
    pub(super) fn park_expired_restoring(&self) -> Result<(), StoreError> {
        for ticket in self.store.list_tickets()? {
            if ticket.state != TicketState::Open {
                continue;
            }
            let id = ticket.id;
            if !self.store.slot_wait(id)?.is_some_and(|wait| {
                wait.cause == "restoring"
                    && wait.since_ms.is_some_and(|since| {
                        self.store.now().0.saturating_sub(since) >= 2 * 60 * 60 * 1_000
                    })
            }) {
                continue;
            }
            let _admission = self.shared.admission();
            if self.shared.lock().running.contains(&id) {
                continue;
            }
            self.store.joined(|| -> Result<(), StoreError> {
                let ticket = self.store.ticket(id)?;
                if ticket.state != TicketState::Open
                    || passes::stands_down(&self.store, id, false)?
                    || self.store.close_requested()?.contains(&id)
                    || !self.store.unfinished_jobs(id)?.is_empty()
                {
                    return Ok(());
                }
                let Some(wait) = self.store.slot_wait(id)? else { return Ok(()) };
                let Some(since) = wait.since_ms else { return Ok(()) };
                if wait.cause != "restoring"
                    || self.store.now().0.saturating_sub(since) < 2 * 60 * 60 * 1_000
                {
                    return Ok(());
                }
                let Some(job) = self.store.jobs(id)?.into_iter().find(|job| job.key == wait.job) else { return Ok(()) };
                let Some((_, _, placed)) = self.store.job_placed(job.id)? else { return Ok(()) };
                let host = if self.store.job_to_review_worker(job.id)? {
                    crate::store::REVIEW_WORKER.to_string()
                } else {
                    placed
                };
                if self.store.host_connected(&host)? {
                    return Ok(());
                }
                let settings = crate::conductor::settings::Settings::new(Arc::new(self.config.clone()), &ticket.repo);
                let shape = Shape::from(&ticket)
                    .on(settings.pipelines().for_kind(ticket.kind))
                    .under(settings.limits());
                let events = crate::conductor::event_read::strict(&self.store.events(id)?)?;
                let facts = Facts::fold(&events);
                let step = match place(shape, &facts, None).position {
                    Position::Run(step) | Position::Wait { step, .. } => step,
                    Position::Park(report) => report.step,
                    Position::Finished => return Ok(()),
                };
                let now = self.store.now().0;
                let holders: Vec<_> = self.store.slot_holds(&host)?.iter().map(|hold| {
                    let ticket = hold.ticket.map_or_else(|| "no ticket".to_string(), |id| TicketId(id).to_string());
                    let age = hold.started_ms.map_or_else(|| "age unknown (not yet claimed)".to_string(), |at| format!("age {} s", now.saturating_sub(at).max(0) / 1_000));
                    format!("slot {}: {ticket}, {}, {age}", hold.slot, hold.key)
                }).collect();
                let holders = if holders.is_empty() { "none currently held".to_string() } else { holders.join("; ") };
                let report = ParkReport {
                    step,
                    reason: ParkReason::Environment,
                    seen: format!("worker has not registered for two hours on {host}; build slot holders: {holders}"),
                    logs: job.log.into_iter().collect(),
                }.with_hints(&settings.environment_hints());
                self.store.append_event(id, "parked", &json!(report))?;
                Ok(())
            })?;
        }
        Ok(())
    }
}
