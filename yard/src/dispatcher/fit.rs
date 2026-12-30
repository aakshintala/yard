//! Harness waits, fit parks, host readings and whether a ticket's step fits
//! its host.

use super::*;

impl Dispatcher {
    /// End each `host:<name>:harness` holder whose gap has gone (D-164-1): the
    /// host reads the holder's step again, as a pick does, under the ticket's
    /// marks as they stand, and a holder with a harness entry to run lets go
    /// on this tick, whatever keeps its pass from starting (a pause, a
    /// backoff, a full host). A host that is not connected, or whose reading
    /// fails, leaves its holders as they are, but for one whose ticket lost a
    /// `not-harness` mark it waited under (D-164-2). A holder that let go needs a
    /// lane again: its admission checks the cap as a start does.
    pub(super) fn end_harness_waits(&self) -> Result<(), StoreError> {
        for open in self.store.open_conditions()? {
            let Some(host) = crate::store::harness_host(&open.name) else {
                continue;
            };
            let known = connected(&self.config, &self.shared, host)
                && !self.shared.lock().awaiting.contains(host);
            if !known {
                // The host's worker cannot read an entry, but a mark taken
                // off is in yardd's own state: that wait ends now (D-164-2).
                for id in self.store.harness_unmarked(&open.name)? {
                    resume_harness_wait(&self.store, &self.shared, &open.name, id)?;
                }
                continue;
            }
            for (id, kind, tier) in self.store.harness_holders(&open.name)? {
                if self.lanes.harness_gap(&self.store, id, host, kind, tier) == Some(false) {
                    resume_harness_wait(&self.store, &self.shared, &open.name, id)?;
                }
            }
        }
        Ok(())
    }

    /// End each `host_fit` park (models.md M6) once the connected host the
    /// ticket is placed on can run an entry of every step of it: a `host:`
    /// mark moved it to a host that fits, or a config change made its host
    /// fit.
    pub(super) fn end_fit_parks(&self) -> Result<(), StoreError> {
        let mut fits = HashMap::new();
        for ticket in self.store.open_tickets()? {
            if self
                .config
                .repos
                .get(&ticket.repo)
                .is_some_and(|repo| repo.access_only)
            {
                continue;
            }
            let events = self.store.history(ticket.id)?;
            let park = events.iter().rev().find(|event| event.name == "parked");
            let host_fit = park.is_some_and(|park| park.payload["reason"] == "host_fit");
            if stopped(&events) != Some("parked") || !host_fit {
                continue;
            }
            let parked_at = park.map(|park| park.seq);
            let host =
                pinned(&events, &self.config).unwrap_or_else(|| self.config.service.host.clone());
            let known = self.config.hosts.contains_key(&host)
                && connected(&self.config, &self.shared, &host)
                && !self.shared.lock().awaiting.contains(&host);
            let tiers = self.tiers(&ticket)?;
            if !known || self.fit_of(&mut fits, &ticket, tiers, &host) != Fit::Fits {
                continue;
            }
            // The park read above may have been released and replaced since:
            // the same one must still stand inside the unpark's transaction.
            const GONE: &str = "the host_fit park it read is gone";
            let still = || {
                let events = self.store.history(ticket.id).map_err(|e| e.to_string())?;
                let last = events.iter().rev().find(|event| event.name == "parked");
                match stopped(&events) == Some("parked") && last.map(|park| park.seq) == parked_at {
                    true => Ok(()),
                    false => Err(GONE.to_string()),
                }
            };
            match self.store.unpark(ticket.id, crate::store::YARDD, still) {
                Ok(_) => {}
                Err(StoreError::Refused { reason, .. }) if reason == GONE => {}
                Err(error) => {
                    eprintln!("yardd: ending {}'s host_fit park: {error}", ticket.id);
                }
            }
        }
        Ok(())
    }

    /// Keep `host:<name>` for each host in `[hosts]` (`docs/design/parks.md`,
    /// section 1): open while its worker is not connected and a ticket
    /// pinned there waits, which is every open one it is placed on that is
    /// not parked, whether or not its claim is live; closed once it is
    /// connected.
    pub(super) fn read_hosts(&self) {
        let mut pinned_to: BTreeMap<String, Vec<TicketId>> = BTreeMap::new();
        match self.store.open_tickets() {
            Ok(tickets) => {
                for ticket in tickets {
                    let Ok(events) = self.store.history(ticket.id) else {
                        continue;
                    };
                    if stopped(&events).is_some() {
                        continue;
                    }
                    if let Some(on) = pinned(&events, &self.config) {
                        pinned_to.entry(on).or_default().push(ticket.id);
                    }
                }
            }
            Err(error) => {
                eprintln!("yardd: reading tickets for the host conditions: {error}");
                return;
            }
        }
        for host in self.config.hosts.keys() {
            let name = format!("host:{host}");
            let kept = match connected(&self.config, &self.shared, host) {
                true => self.store.condition_close(&name).map(|_| ()),
                false => {
                    let mut waiting = pinned_to.remove(host).unwrap_or_default();
                    // A ticket placed elsewhere whose host check waits.
                    match crate::service::hosts::waiting_on(&self.store, host) {
                        Ok(tickets) => waiting.extend(tickets),
                        Err(error) => eprintln!("yardd: reading who waits on {host}: {error}"),
                    }
                    waiting.sort();
                    waiting.dedup();
                    match waiting.is_empty() && !matches!(self.is_open(&name), Ok(true)) {
                        true => Ok(()),
                        false => self.store.condition_set(&name, &waiting, None),
                    }
                }
            };
            if let Err(error) = kept {
                eprintln!("yardd: the {name} condition: {error}");
            }
        }
    }

    /// Keep each `quota:<step>` condition (`docs/design/models.md`, section
    /// 4) from this tick's launch: its holders are the ready tickets it kept
    /// from launching, `skipped`, and those in flight, or at work now, that a
    /// pass left waiting on it. What it names is every holder's providers,
    /// not the last to write. Opened by the first ticket skipped; closed,
    /// with the clearing note when it alerted, on the tick where none is.
    pub(super) fn keep_quota(
        &self,
        skipped: &BTreeMap<String, Vec<(TicketId, Vec<String>)>>,
        in_flight: &BTreeSet<TicketId>,
    ) -> Result<(), StoreError> {
        let open = self.store.open_conditions()?;
        let mut names: BTreeSet<String> = open
            .iter()
            .filter(|open| open.name.starts_with("quota:"))
            .map(|open| open.name.clone())
            .collect();
        names.extend(skipped.keys().map(|kind| format!("quota:{kind}")));
        for name in names {
            let kind = name.trim_start_matches("quota:");
            let ready = skipped.get(kind).map_or(&[][..], Vec::as_slice);
            // One transaction reads the holders it keeps: a pass that holds
            // the condition between the snapshot above and this write is
            // neither dropped nor closed over, and keeps its own reasons.
            self.store.quota_keep(&name, ready, |id| {
                in_flight.contains(&id) || self.at_work(id)
            })?;
        }
        Ok(())
    }

    /// Keep `fit:<step>` (models.md M6): open with the ready tickets no host
    /// fits whose first step no host can run is `step`, naming each host and
    /// why; closed once no ticket waits on it.
    pub(super) fn keep_fit(
        &self,
        unfit: &BTreeMap<String, Vec<(TicketId, Vec<String>)>>,
    ) -> Result<(), StoreError> {
        for open in self.store.open_conditions()? {
            if let Some(step) = open.name.strip_prefix("fit:")
                && !unfit.contains_key(step)
            {
                self.store.condition_close(&open.name)?;
            }
        }
        for (step, tickets) in unfit {
            let ids: Vec<TicketId> = tickets.iter().map(|(id, _)| *id).collect();
            let mut lines: Vec<&str> = Vec::new();
            for line in tickets.iter().flat_map(|(_, why)| why) {
                if !lines.contains(&line.as_str()) {
                    lines.push(line);
                }
            }
            let detail = lines.join("; ");
            self.store
                .condition_set(&format!("fit:{step}"), &ids, Some(&detail))?;
        }
        Ok(())
    }

    /// `ticket`'s tiers now, as its passes read them.
    pub(super) fn tiers(&self, ticket: &Ticket) -> Result<Tiers, StoreError> {
        // A row that does not parse is logged and counted, and left out.
        let events = crate::conductor::event_read::lenient(&self.store.history(ticket.id)?);
        let facts = Facts::fold(&events);
        Ok(Tiers {
            set: ticket.tier,
            raised: facts.raised,
            diagnose_deep: facts.diagnose_deep,
        })
    }

    /// Whether `host` can run an entry of every step of `ticket`'s pipeline,
    /// by each step's list, the host's harness refusals and the ticket's
    /// marks, and the first step it cannot when it cannot; quota is not read
    /// (models.md M6). A read that fails is [`Fit::Unread`], never a fit.
    /// Each answer is kept in `fits` for the tick.
    pub(super) fn fit_of(
        &self,
        fits: &mut HashMap<String, Fit>,
        ticket: &Ticket,
        tiers: Tiers,
        host: &str,
    ) -> Fit {
        let diagnoses = Shape::from(ticket).diagnoses();
        // A malformed row is the ticket's own error, returned before the
        // shared fit cache is read or written (t-1090).
        let target = match self.stop_target(ticket) {
            Ok(target) => target,
            Err(error) => {
                eprintln!("yardd: {} fit unread: {error}", ticket.id);
                return Fit::Unread;
            }
        };
        for kind in PIPELINE
            .into_iter()
            .filter(|kind| *kind != JobKind::Diagnose || diagnoses)
        {
            let tier = tiers.of(kind);
            let node = match &target {
                Some((step, node)) if *step == kind => Some(node.as_str()),
                _ => None,
            };
            let key = format!(
                "{host}\n{}\n{kind}\n{tier:?}\n{:?}\n{node:?}",
                ticket.repo, ticket.not_harness
            );
            let fit = *fits.entry(key).or_insert_with(|| {
                match self
                    .lanes
                    .harness_gap(&self.store, ticket.id, host, kind, tier)
                {
                    Some(true) => Fit::Gap(kind),
                    Some(false) => match node {
                        Some(node) => self.stop_fit(ticket, host, kind, tier, node),
                        None => Fit::Fits,
                    },
                    None => Fit::Unread,
                }
            });
            if fit != Fit::Fits {
                return fit;
            }
        }
        Fit::Fits
    }

    /// The kind and pipeline node of the model job `ticket` runs next, which
    /// a dispatch stop is read for; `None` where its step runs no model job.
    /// A review or verify is under the node its configured pipeline runs it
    /// as, as the conductor records a stop (`Pipeline::reviewer_node`).
    /// A row that does not parse is an error, so the fit is unread (t-1090).
    pub(super) fn stop_target(
        &self,
        ticket: &Ticket,
    ) -> Result<Option<(JobKind, String)>, StoreError> {
        if let Some(target) = self
            .stop_targets
            .borrow()
            .as_ref()
            .and_then(|targets| targets.get(&ticket.id))
        {
            return Ok(target.clone());
        }
        #[cfg(test)]
        self.stop_target_reads.set(self.stop_target_reads.get() + 1);
        let target = self.read_stop_target(ticket)?;
        if let Some(targets) = self.stop_targets.borrow_mut().as_mut() {
            targets.insert(ticket.id, target.clone());
        }
        Ok(target)
    }

    fn read_stop_target(&self, ticket: &Ticket) -> Result<Option<(JobKind, String)>, StoreError> {
        let events = crate::conductor::event_read::strict(&self.store.history(ticket.id)?)?;
        let facts = Facts::fold(&events);
        let shape = self.config.shape(ticket);
        let step = match place(shape, &facts, None).position {
            Position::Run(step) | Position::Wait { step, .. } => step,
            _ => return Ok(None),
        };
        Ok(match step {
            Step::Review => {
                let node = shape.pipeline.reviewer_node(shape, &facts, false);
                let kind = match shape.pipeline.node(&node).map(|node| node.kind) {
                    Some(NodeType::Review(crate::store::ReviewKind::Behaviour)) => {
                        JobKind::Behaviour
                    }
                    _ => JobKind::Review,
                };
                Some((kind, node))
            }
            Step::Verify => Some((
                JobKind::Verify,
                shape.pipeline.verify_node(&facts).to_string(),
            )),
            Step::Claim | Step::Questions => Some((JobKind::Questions, "questions".to_string())),
            Step::Diagnose => Some((JobKind::Diagnose, "diagnose".to_string())),
            Step::Build => Some((JobKind::Build, "build".to_string())),
            Step::Fix => Some((JobKind::Fix, "fix".to_string())),
            Step::Plan => Some((JobKind::Plan, "plan".to_string())),
            Step::PlanVerify => Some((JobKind::PlanVerify, "plan_verify".to_string())),
            _ => None,
        })
    }

    /// Whether dispatch stops on `host` (models.md, amendment 2026-12-11)
    /// leave `ticket` an entry of its `kind` list at `tier` there, under the
    /// pipeline node `node`: [`Fit::Stopped`] when they keep every entry out
    /// that the host and marks allow. Quota is not read, as for a harness gap.
    fn stop_fit(
        &self,
        ticket: &Ticket,
        host: &str,
        kind: JobKind,
        tier: crate::types::Tier,
        node: &str,
    ) -> Fit {
        // A review, behaviour or verify that review trust sends to the review
        // worker runs there whichever host holds the ticket, so a stop of it
        // is no reason to place the ticket elsewhere.
        if matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify)
            && self.store.review_trusted().unwrap_or(true)
        {
            return Fit::Fits;
        }
        let stopped = match self.store.dispatch_stopped(host, node) {
            Ok(stopped) if stopped.is_empty() => return Fit::Fits,
            Ok(stopped) => stopped,
            Err(_) => return Fit::Unread,
        };
        let quota = crate::ports::job_runner::QuotaView {
            stopped,
            ..Default::default()
        };
        match self
            .lanes
            .fit_pick(&self.store, ticket.id, host, kind, tier, &quota)
        {
            Some(pick) if pick.chosen.is_none() => Fit::Stopped(kind),
            Some(_) => Fit::Fits,
            None => Fit::Unread,
        }
    }

    /// Why each of `hosts` can run no entry of the step it cannot: the host,
    /// that step and each entry it passes over, with why.
    pub(super) fn unfit_why(
        &self,
        ticket: &Ticket,
        tiers: Tiers,
        hosts: &[(String, JobKind)],
        quota: &crate::ports::job_runner::QuotaView,
    ) -> Vec<String> {
        hosts
            .iter()
            .map(|(host, step)| {
                let skipped = self
                    .lanes
                    .fit_pick(&self.store, ticket.id, host, *step, tiers.of(*step), quota)
                    .map(|pick| pick.skipped)
                    .unwrap_or_default();
                let entries: Vec<String> = skipped
                    .iter()
                    .map(|(entry, why)| format!("{entry} ({why})"))
                    .collect();
                match entries.is_empty() {
                    true => format!(
                        "{host}: {step}: no entry it can run",
                        host = crate::config::shown_host(host)
                    ),
                    false => format!(
                        "{host}: {step}: {}",
                        entries.join(", "),
                        host = crate::config::shown_host(host)
                    ),
                }
            })
            .collect()
    }

    /// Whether `id` has a pass running now or holds a claim on a host: it
    /// was not in this tick's snapshot of the held tickets, but it is no
    /// ticket that went away, so a condition it holds keeps it. A read that
    /// fails says yes.
    fn at_work(&self, id: TicketId) -> bool {
        self.shared.lock().running.contains(&id)
            || self.config.hosts.keys().any(|host| {
                self.store
                    .held_by(&holder(host))
                    .map_or(true, |held| held.contains(&id))
            })
    }

    /// Read the disks and memory of each host that runs in this process,
    /// as a worker reads its own for its heartbeat. Off in tests, which set
    /// a host's reading themselves.
    pub(super) fn read_local_gauges(&self) {
        if !self.shared.reads_local_gauges() {
            return;
        }
        let _disk = self.shared.disk.lock().unwrap_or_else(|e| e.into_inner());
        for (name, host) in &self.config.hosts {
            if !self.config.remote(name) {
                let gauges = host.guards().read(&self.config.worktrees);
                self.shared.slots(name).set_gauges(Some(gauges));
            }
        }
    }

    /// Keep `host:<name>:disk`, `host:<name>:memory` and `host:<name>:cpu`
    /// (repos.md section 5 and Amendment 2026-12-12; D-180-1): open once
    /// work waited on a limit the host is past, with the tickets placed on
    /// the host that it held; closed once the host is back within the
    /// limit. A host past a limit that nothing waited on opens no record.
    /// Each host's CPU pressure is sampled for `GET /api/system`.
    pub(super) fn read_guards(&self) {
        for name in self.config.hosts.keys() {
            let slots = self.shared.slots(name);
            self.sample_cpu_pressure(name);
            for limit in Limit::ALL {
                let condition = limit.condition(name);
                let mut shortages = if limit == Limit::Disk {
                    slots.disk_shortages()
                } else {
                    Vec::new()
                };
                if !shortages.is_empty() {
                    let held = shortages.iter().filter_map(|(id, _, _, _)| *id).collect();
                    if let Ok(active) = self.waiting_on(name, &held) {
                        for id in held.difference(&active.into_iter().collect()) {
                            slots.clear_restored_disk_wait(*id);
                        }
                        shortages = slots.disk_shortages();
                    }
                }
                let passed = slots.passed(limit);
                if passed.is_none() {
                    slots.clear_guarded(limit);
                }
                let kept = if !shortages.is_empty() {
                    let mut held = slots.guarded(limit).unwrap_or_default();
                    held.extend(shortages.iter().filter_map(|(ticket, _, _, _)| *ticket));
                    let why = passed.unwrap_or_else(|| {
                        shortages
                            .iter()
                            .map(|(_, repo, free, required)| {
                                format!("{repo} needs {required} GB free, {free} GB free")
                            })
                            .collect::<Vec<_>>()
                            .join("; ")
                    });
                    self.waiting_on(name, &held).and_then(|tickets| {
                        self.store.condition_set(&condition, &tickets, Some(&why))
                    })
                } else {
                    match passed {
                        None => self.store.condition_close(&condition).map(drop),
                        Some(why) => match slots.guarded(limit) {
                            None => Ok(()),
                            Some(held) => self.waiting_on(name, &held).and_then(|tickets| {
                                self.store.condition_set(&condition, &tickets, Some(&why))
                            }),
                        },
                    }
                };
                if let Err(error) = kept {
                    eprintln!("yardd: the {condition} condition: {error}");
                }
            }
        }
    }

    /// Of `held`, the tickets still open, not stopped and placed on `host`.
    fn waiting_on(
        &self,
        host: &str,
        held: &BTreeSet<TicketId>,
    ) -> Result<Vec<TicketId>, StoreError> {
        let mut waiting = Vec::new();
        for id in held {
            if self.store.ticket(*id)?.state != TicketState::Open {
                continue;
            }
            let events = self.store.history(*id)?;
            if stopped(&events).is_none() && pinned(&events, &self.config).as_deref() == Some(host)
            {
                waiting.push(*id);
            }
        }
        Ok(waiting)
    }

    pub(super) fn is_open(&self, name: &str) -> Result<bool, StoreError> {
        Ok(self
            .store
            .open_conditions()?
            .iter()
            .any(|open| open.name == name))
    }

    /// Try again to stop the jobs of each ticket whose stop failed, whatever
    /// the ticket's state, unless a pass over it runs. Each job keeps its
    /// build slot until its stop succeeds.
    /// Only the jobs whose stop failed are stopped again, and not while the
    /// host's worker has not registered: its reservation is still deciding
    /// which jobs hold slots.
    pub(super) fn stop_again(&self) {
        let state = self.shared.lock().clone();
        let mut by_ticket: BTreeMap<TicketId, Vec<String>> = BTreeMap::new();
        for (key, id) in state.unstopped {
            by_ticket.entry(id).or_default().push(key);
        }
        // A ticket whose jobs could not be listed has no keys: all of them.
        for id in &state.unlisted {
            by_ticket.remove(id);
        }
        let unlisted = state.unlisted.iter().map(|id| (*id, None));
        let keyed = by_ticket
            .iter()
            .map(|(id, keys)| (*id, Some(keys.as_slice())));
        for (id, keys) in unlisted.chain(keyed) {
            let host = crate::service::ticket_host(&self.store, &self.config, id)
                .unwrap_or_else(|_| self.config.service.host.clone());
            if state.awaiting.contains(&host) {
                continue;
            }
            // The mark and its host go in together, so status and admission
            // count the stop on the host that holds the jobs.
            let marked = {
                let mut state = self.shared.lock();
                let marked = state.running.insert(id);
                if marked {
                    state.on_host.insert(id, host);
                }
                marked
            };
            if marked {
                stop_jobs(&*self.lanes, &self.shared, id, keys);
            }
        }
    }
}
