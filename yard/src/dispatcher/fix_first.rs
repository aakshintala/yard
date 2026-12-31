//! A red main's fix goes first (`docs/design/ci-throughput.md`, section 6):
//! the lane of a ticket waiting on CI goes to the fix when no host that can
//! run it has one free, and the ticket has it back once a lane frees there
//! or the fix's mark is no longer in effect.
//!
//! Holds: A red main's fix taking the lane of a ticket waiting on CI: the
//! victim, its `evicted` park and its unpark (ci-throughput.md section 6).
//!
//! Edit it for: Which ticket is evicted for a fix and when it has its lane
//! back.

use super::*;

/// The event an eviction records on its victim, beside its `evicted` park;
/// its payload is defined at `conductor::event::TICKET_EVICTED`.
pub(crate) const EVICTED: &str = "ticket.evicted";

/// The open wait reasons of a ticket in `wait_ci` (`ci`, `ci_queued`).
const IN_WAIT_CI: [&str; 2] = ["ci", "ci_queued"];

impl Dispatcher {
    /// Unpark each ticket parked `evicted` once a lane frees on the host it
    /// is held on, or the fix it gave its lane to merged, closed, or is no
    /// longer the fix of a red main, whichever comes first. A lane that
    /// frees while a fix that can run on the host still waits for one is
    /// the fix's: the victim is let go only when no such fix needs it.
    pub(super) fn end_evictions(&self) -> Result<(), StoreError> {
        let effective = self.store.effective_priorities()?;
        let in_flight = in_flight(&self.store, &self.config, &self.shared, None)?;
        let needing = self.fixes_needing_lanes()?;
        for ticket in self.store.open_tickets()? {
            if self
                .config
                .repos
                .get(&ticket.repo)
                .is_some_and(|repo| repo.access_only)
            {
                continue;
            }
            let events = self.store.lane_records(ticket.id)?;
            let park = events.iter().rev().find(|event| event.name == "parked");
            let evicted = park.is_some_and(|park| park.payload["reason"] == "evicted");
            if stopped(&events) != Some("parked") || !evicted {
                continue;
            }
            let parked_at = park.map(|park| park.seq);
            let fix = events
                .iter()
                .rev()
                .find(|event| event.name == EVICTED)
                .and_then(|event| event.payload["for"].as_str())
                .and_then(|fix| fix.parse::<TicketId>().ok());
            let fix_over = fix.is_none_or(|fix| {
                effective
                    .get(&fix)
                    .is_none_or(|level| level.fixes_main_at.is_none())
            });
            let freed = !fix_over && {
                let host = self
                    .held_on(ticket.id)?
                    .or_else(|| pinned(&events, &self.config));
                match host {
                    Some(host) => {
                        let lanes = caps(&self.store, &self.config, &self.shared, &host)?.lanes;
                        let used = in_flight.iter().filter(|(on, _)| *on == host).count();
                        let wanted = needing.iter().any(|(_, hosts)| hosts.contains(&host));
                        used < lanes as usize && !wanted
                    }
                    None => true,
                }
            };
            if !fix_over && !freed {
                continue;
            }
            const GONE: &str = "the evicted park it read is gone";
            let still = || {
                let events = self
                    .store
                    .lane_records(ticket.id)
                    .map_err(|e| e.to_string())?;
                let last = events.iter().rev().find(|event| event.name == "parked");
                match stopped(&events) == Some("parked") && last.map(|park| park.seq) == parked_at {
                    true => Ok(()),
                    false => Err(GONE.to_string()),
                }
            };
            match self.store.unpark(ticket.id, crate::store::YARDD, still) {
                Ok(_) => {}
                Err(StoreError::Refused { reason, .. }) if reason == GONE => {}
                Err(error) => eprintln!("yardd: ending {}'s evicted park: {error}", ticket.id),
            }
        }
        Ok(())
    }

    /// For each fix of a red main that waits for a lane where every host
    /// that can run it is full, past its worker's `capacity` as well, park
    /// one ticket in `wait_ci` with no job running on those hosts, the last
    /// in start order, with reason `evicted`. It keeps its claim, and its
    /// lane goes to the fix in this tick's launch. A victim is never a
    /// running ticket and never another fix. Returns the tickets evicted.
    pub(super) fn evict_for_fixes(&self) -> Result<Vec<TicketId>, StoreError> {
        let mut evicted = Vec::new();
        for (fix, hosts) in self.fixes_needing_lanes()? {
            let in_flight = in_flight(&self.store, &self.config, &self.shared, None)?;
            let mut full = Vec::new();
            for host in hosts {
                let lanes = caps(&self.store, &self.config, &self.shared, &host)?.lanes;
                let used = in_flight.iter().filter(|(on, _)| *on == host).count();
                let over = may_pass_cap(
                    &self.config,
                    &self.shared,
                    &fix,
                    false,
                    &in_flight,
                    &host,
                    used,
                    lanes,
                );
                if used < lanes as usize || over {
                    full.clear();
                    break;
                }
                full.push(host);
            }
            let Some(victim) = self.victim(&full)? else {
                continue;
            };
            let seen = format!("its lane went to {}, the fix of a red main", fix.id);
            self.store.joined(|| {
                park_here(&self.store, victim, ParkReason::Evicted, seen)?;
                self.store.append_event(
                    victim,
                    EVICTED,
                    &json!({"by": crate::store::YARDD, "for": fix.id.to_string()}),
                )?;
                Ok::<(), StoreError>(())
            })?;
            evicted.push(victim);
        }
        Ok(evicted)
    }

    /// The fixes of a red main that wait for a lane, in start order, each
    /// with the hosts that can run it: the host holding or pinning it, else
    /// each connected host that serves its repo and fits its steps.
    fn fixes_needing_lanes(&self) -> Result<Vec<(Ticket, Vec<String>)>, StoreError> {
        let effective = self.store.effective_priorities()?;
        let (running, resumed) = {
            let state = self.shared.lock();
            (state.running.clone(), state.harness_resumed.clone())
        };
        let jobs = running_jobs(&self.config, &self.shared);
        let ready: BTreeSet<TicketId> = self
            .store
            .ready_ordered()?
            .into_iter()
            .map(|(ticket, _)| ticket.id)
            .collect();
        let mut fixes: Vec<(Option<Timestamp>, Ticket)> = Vec::new();
        for ticket in self.store.open_tickets()? {
            if self
                .config
                .repos
                .get(&ticket.repo)
                .is_some_and(|repo| repo.access_only)
            {
                continue;
            }
            let Some(at) = effective
                .get(&ticket.id)
                .and_then(|level| level.fixes_main_at)
            else {
                continue;
            };
            if running.contains(&ticket.id)
                || jobs.contains(&ticket.id)
                || stands_down(&self.store, ticket.id, false)?
            {
                continue;
            }
            let held = self.held_on(ticket.id)?.is_some();
            let waiting = match held {
                true => {
                    resumed.contains(&ticket.id)
                        || standing(&self.store, ticket.id)? == Standing::Waiting
                }
                false => ready.contains(&ticket.id),
            };
            if waiting {
                fixes.push((Some(at), ticket));
            }
        }
        fixes.sort_by_key(|(at, ticket)| (*at, ticket.id));
        let mut out = Vec::new();
        let mut fits = HashMap::new();
        for (_, ticket) in fixes {
            let events = self.store.lane_records(ticket.id)?;
            // A held or pinned fix has one host, an unplaced one any; either
            // must be one the fix can start on now.
            let named = self
                .held_on(ticket.id)?
                .or_else(|| pinned(&events, &self.config));
            let tiers = self.tiers(&ticket)?;
            let mut hosts = Vec::new();
            for host in self.config.hosts.keys() {
                if named.as_ref().is_some_and(|named| named != host) {
                    continue;
                }
                let can = connected(&self.config, &self.shared, host)
                    && !self.shared.lock().awaiting.contains(host)
                    && serves(&self.config, &self.shared, host, &ticket.repo)
                    && self.fit_of(&mut fits, &ticket, tiers, host) == Fit::Fits;
                if can {
                    hosts.push(host.clone());
                }
            }
            if !hosts.is_empty() {
                out.push((ticket, hosts));
            }
        }
        Ok(out)
    }

    /// Of the tickets held on `hosts` that wait on CI and take a lane with
    /// no pass or job running, none of them a fix, the last in start order.
    fn victim(&self, hosts: &[String]) -> Result<Option<TicketId>, StoreError> {
        let (running, resumed) = {
            let state = self.shared.lock();
            (state.running.clone(), state.harness_resumed.clone())
        };
        let jobs = running_jobs(&self.config, &self.shared);
        let mut candidates = Vec::new();
        for host in hosts {
            for id in self.store.held_by(&holder(host))? {
                if running.contains(&id) || jobs.contains(&id) || resumed.contains(&id) {
                    continue;
                }
                let ticket = self.store.ticket(id)?;
                if ticket.state != TicketState::Open
                    || ticket.fixes_main
                    || self
                        .config
                        .repos
                        .get(&ticket.repo)
                        .is_some_and(|repo| repo.access_only)
                {
                    continue;
                }
                let in_wait_ci = self
                    .store
                    .open_wait(id)?
                    .is_some_and(|open| IN_WAIT_CI.contains(&open.reason.as_str()));
                if in_wait_ci && standing(&self.store, id)? == Standing::Taking {
                    candidates.push((id, Some(host.clone())));
                }
            }
        }
        Ok(self
            .lane_order(candidates, &[])?
            .last()
            .map(|(id, _, _)| *id))
    }

    /// The host whose claim holds `id`, if any.
    fn held_on(&self, id: TicketId) -> Result<Option<String>, StoreError> {
        for host in self.config.hosts.keys() {
            if self.store.held_by(&holder(host))?.contains(&id) {
                return Ok(Some(host.clone()));
            }
        }
        Ok(None)
    }
}
