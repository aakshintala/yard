//! Moving a placed ticket to a free host after a long wait for a lane
//! (parks.md section 3, "Moved after a lane wait").

use super::*;
use crate::store::LaneMove;

/// The wait row's `detail` of a ticket a move would give work up for.
pub const NO_SAVE: &str = "not moved: no save after the last job";

impl Dispatcher {
    /// Move every placed ticket that has waited `service.lane_wait_move_secs`
    /// for a lane on its host to the host with the most free lanes. Runs
    /// before the tick's launch, so the moved ticket is placed on its new
    /// host, claimed and started in the same tick.
    pub(super) fn move_waited(&mut self) -> Result<(), StoreError> {
        let secs = self.config.service.lane_wait_move_secs;
        if secs == 0 {
            return Ok(());
        }
        let now = self.store.now();
        let waits = self.store.open_waits()?;
        // The tickets already given a lane on each host this tick.
        let mut given: BTreeMap<String, i64> = BTreeMap::new();
        for wait in &waits {
            if wait.reason != "lane_cap" || wait.cause.as_deref() != Some("placed") {
                continue;
            }
            let Some(from) = wait.host.as_deref() else {
                continue;
            };
            let waited = now.0 - wait.since.0;
            if waited < i64::try_from(secs).unwrap_or(i64::MAX).saturating_mul(1000) {
                continue;
            }
            let id = wait.ticket;
            if !self.may_move(id, from)? {
                continue;
            }
            let ticket = self.store.ticket(id)?;
            let Some(to) = self.move_target(&ticket, from, &given)? else {
                continue;
            };
            match self
                .store
                .move_after_lane_wait(id, from, &to, waited / 60_000)
            {
                Ok(LaneMove::Moved(_)) => {
                    *given.entry(to).or_default() += 1;
                    if connected(&self.config, &self.shared, from)
                        && let Err(err) = self.lanes.remove_worktree(from, &ticket.repo, id)
                    {
                        eprintln!("yardd: removing {id}'s worktree on {from}: {err}");
                    }
                }
                Ok(LaneMove::NoSave) => {
                    if wait.detail.as_deref() != Some(NO_SAVE) {
                        self.store.wait_detail(id, NO_SAVE)?;
                    }
                }
                Err(err) => eprintln!("yardd: moving {id} from {from} to {to}: {err}"),
            }
        }
        Ok(())
    }

    /// Whether `id`, waiting for a lane on `from`, is one the "Which
    /// tickets" row moves: open, placed on `from`, with no host mark, no
    /// job running or pending, and not parked, held or blocked.
    fn may_move(&self, id: TicketId, from: &str) -> Result<bool, StoreError> {
        let ticket = self.store.ticket(id)?;
        if ticket.state != TicketState::Open || ticket.host_mark.is_some() {
            return Ok(false);
        }
        if placed(&self.store.events(id)?) != Some(from) {
            return Ok(false);
        }
        if self.shared.lock().running.contains(&id) || !self.store.unfinished_jobs(id)?.is_empty() {
            return Ok(false);
        }
        Ok(!stands_down(&self.store, id, false)?)
    }

    /// The host the "Where it goes" row sends `ticket` to from `from`: a
    /// connected host that lists its repo, takes it under the host marks,
    /// fits its pipeline, is not refusing on a gauge or on tools, and has a
    /// lane free once its own placed tickets have theirs. The one with the
    /// most free, ties in config order; `None` when no host has one.
    fn move_target(
        &self,
        ticket: &Ticket,
        from: &str,
        given: &BTreeMap<String, i64>,
    ) -> Result<Option<String>, StoreError> {
        let (config, shared, store) = (&self.config, &self.shared, &self.store);
        let repo = ticket.repo.as_str();
        let in_flight = in_flight(store, config, shared, Some(ticket.id))?;
        let awaiting = shared.lock().awaiting.clone();
        let ready = store.ready_ordered()?;
        let tiers = self.tiers(ticket)?;
        let mut best: Option<(i64, String)> = None;
        for host in config.host_order() {
            if host == from
                || !connected(config, shared, host)
                || awaiting.contains(host)
                || !serves(config, shared, host, repo)
                || mark_bars(config, shared, ticket, host, false).is_some()
                || shared.slots(host).unread()
                || shared.slots(host).past_a_limit().is_some()
                || self.no_tools(host)
                || self.fit_of(&mut HashMap::new(), ticket, tiers, host) != Fit::Fits
            {
                continue;
            }
            let used = in_flight.iter().filter(|(on, _)| on == host).count() as i64;
            let own = self.placed_waiting(host, &ready)?;
            let lanes = i64::from(caps(store, config, shared, host)?.lanes);
            let given = given.get(host).copied().unwrap_or(0);
            let mut free = lanes - used - own.len() as i64 - given;
            if let Some(most) = config.repos.get(repo).and_then(|settings| settings.lanes) {
                let mine =
                    repo_lanes(&in_flight, host, repo) + own.iter().filter(|r| *r == repo).count();
                free = free.min(i64::from(most) - mine as i64 - given);
            }
            if free > 0 && best.as_ref().is_none_or(|(most, _)| free > *most) {
                best = Some((free, host.clone()));
            }
        }
        Ok(best.map(|(_, host)| host))
    }

    /// The repos of the tickets placed on `host` that wait to take a lane
    /// there this tick: the held ones waiting for one, and the ready ones
    /// pinned there, that nothing stands down.
    fn placed_waiting(
        &self,
        host: &str,
        ready: &[(Ticket, crate::store::Effective)],
    ) -> Result<Vec<String>, StoreError> {
        let mut repos = Vec::new();
        for id in self.store.held_by(&holder(host))? {
            if standing(&self.store, id)? == Standing::Waiting
                && !stands_down(&self.store, id, false)?
            {
                repos.push(self.store.ticket(id)?.repo);
            }
        }
        for (other, _) in ready {
            if pinned(&self.store.events(other.id)?, &self.config).as_deref() == Some(host)
                && !stands_down(&self.store, other.id, false)?
            {
                repos.push(other.repo.clone());
            }
        }
        Ok(repos)
    }

    /// Whether `host`'s worker refuses jobs for want of the pinned tools
    /// (worker.md section 6b, `no_tools`).
    fn no_tools(&self, host: &str) -> bool {
        let workers = &self.shared.workers;
        workers.pinning()
            && workers.get(host).is_some_and(|connection| {
                let tools = connection.tools();
                tools.pinned && tools.at.is_none()
            })
    }
}
