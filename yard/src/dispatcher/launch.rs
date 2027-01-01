//! Launching passes: which tickets start this tick, and in what order.

use super::*;

impl Dispatcher {
    pub(super) fn launch(
        &mut self,
        progress: &TickRunning<'_>,
    ) -> Result<Vec<TicketId>, StoreError> {
        progress.step("loading the tickets");
        for host in self.config.hosts.keys() {
            apply_caps(&self.store, &self.config, &self.shared, host)?;
        }
        apply_review_job_cap(&self.shared);
        end_merge_waits(&self.store, &self.config, &self.shared)?;
        // Before placement: a moved ticket is placed on its new host and
        // starts there this tick.
        hosts::restore_slot_places(&self.store, &self.shared)?;
        self.move_for_own_work()?;
        self.move_slot_waited()?;
        self.move_waited()?;
        self.shared.wake.retry_slots(&mut self.shared.lock());
        // Observation of an already-started job must survive a reload or a
        // daemon restart. These passes may finish and save, but the conductor
        // boundary and start gate forbid new work and PR reads.
        let closing_access = self.store.close_requested()?;
        for ticket in self.store.open_tickets()? {
            if !self
                .config
                .repos
                .get(&ticket.repo)
                .is_some_and(|repo| repo.access_only)
                || closing_access.contains(&ticket.id)
                || self.shared.lock().running.contains(&ticket.id)
            {
                continue;
            }
            let jobs = self.store.unfinished_jobs(ticket.id)?;
            if jobs.is_empty() {
                continue;
            }
            let Some(on) = self.store.job_host(&jobs[0].key)? else {
                continue;
            };
            if !self.config.hosts.contains_key(&on) || !connected(&self.config, &self.shared, &on) {
                continue;
            }
            {
                let mut state = self.shared.lock();
                if !state.running.insert(ticket.id) {
                    continue;
                }
                state.on_host.insert(ticket.id, on);
            }
            self.start(ticket.id);
        }
        let state = self.shared.lock().clone();
        // Held tickets run on the host that holds them; ready ones are
        // placed below; a requested close drops the claim and may have open
        // blockers, so it can be in neither list, and runs where it is
        // placed. A ticket in two lists is let in once: only its first
        // entry is kept, because a quick pass can end before the second
        // entry is judged, and `admit` would then let it in again.
        let mut candidates: Vec<(TicketId, Option<String>)> = Vec::new();
        // The held tickets that wait for a lane (unparked, or let go of a
        // harness wait) and the ready ones, in the order lanes go to them.
        let mut waiting: Vec<(TicketId, Option<String>)> = Vec::new();
        // The held tickets that take a lane: their waits hold one.
        let mut taking: BTreeSet<TicketId> = BTreeSet::new();
        // The held tickets waiting on GitHub's checks without a lane. Their
        // passes need none to read, so they are judged with the held ones,
        // ahead of every ticket waiting for a lane (worker.md section 6a).
        let mut released: BTreeSet<TicketId> = BTreeSet::new();
        for host in self.config.hosts.keys() {
            for id in self.store.held_by(&holder(host))? {
                match standing(&self.store, id)? {
                    Standing::Released => {
                        released.insert(id);
                        candidates.push((id, Some(host.clone())));
                    }
                    Standing::Taking if !state.harness_resumed.contains(&id) => {
                        taking.insert(id);
                        candidates.push((id, Some(host.clone())));
                    }
                    _ => waiting.push((id, Some(host.clone()))),
                }
            }
        }
        // In start order (`docs/design/order.md`, section 3).
        let ready = self.store.ready_ordered()?;
        waiting.extend(ready.iter().map(|(ticket, _)| (ticket.id, None)));
        let ordered = self.lane_order(waiting, &ready)?;
        // A repo's held lanes go to it only while it has a ticket here that
        // could take one (repos.md section 5, "Lanes held for a repo").
        let wanted = self.lane_wanted(&ordered)?;
        self.shared.lock().lane_wanted = wanted;
        let keys: BTreeMap<TicketId, LaneKey> =
            ordered.iter().map(|(id, _, key)| (*id, *key)).collect();
        // The waiting tickets are taken one at a time, after the held ones: a
        // repo's lane share picks each from what is left and what is held by
        // then (order.md section 3).
        let mut shares = Shares::count(
            &self.store,
            &self.config,
            &state.running,
            &state.harness_resumed,
        )?;
        let closing = self.store.close_requested()?;
        let mut places = Vec::new();
        let mut hosts = BTreeMap::new();
        // Each ticket's place in lane order with no share.
        let mut positions = BTreeMap::new();
        for (at, (id, host, key)) in ordered.into_iter().enumerate() {
            let ticket = self.store.ticket(id)?;
            let movable =
                key.share_may_move() && !closing.contains(&id) && key.slot_wait_age.is_none();
            places.push(shares.place(&ticket, movable, at));
            hosts.insert(id, host);
            positions.insert(id, at);
        }
        let mut queue = Queue::new(places);
        // Compare repos by lanes actually held, not by unrelated milestone
        // positions. The count spans hosts; admission still chooses a host.
        let mut held = Vec::new();
        for host in self.config.hosts.keys() {
            held.extend(self.store.held_by(&holder(host))?);
        }
        let mut counted: BTreeSet<TicketId> = admits::lanes_in_use(
            &self.store,
            &held,
            &state.running,
            &state.harness_resumed,
            None,
        )?
        .taking
        .into_iter()
        .collect();
        let mut repo_lanes: BTreeMap<String, usize> = BTreeMap::new();
        for id in &counted {
            *repo_lanes.entry(self.store.ticket(*id)?.repo).or_default() += 1;
        }
        let mut medians = Medians::new();
        let mut launched = Vec::new();
        let mut unplaced = std::collections::BTreeMap::new();
        // A ticket placed on a host that left `[hosts]` waits, whether it
        // holds a claim, is blocked or is a candidate below. One whose repo
        // the config does not name can never run (repos.md, S2).
        for ticket in self.store.open_tickets()? {
            if !self.config.repos.contains_key(&ticket.repo) {
                let why = format!("repo {} is not in the config", ticket.repo);
                unplaced.insert(ticket.id, (ticket.repo.clone(), why));
                continue;
            }
            if let Some(on) = placed(&self.store.lane_records(ticket.id)?)
                .filter(|on| !self.config.hosts.contains_key(*on))
            {
                unplaced.insert(
                    ticket.id,
                    (ticket.repo.clone(), not_in_hosts(ticket.id, on)),
                );
            }
        }
        let now = self.clock.monotonic();
        // Launching reads `critical` as out: a ticket not yet in flight does
        // not start on a provider kept for those that are (models.md, section 3).
        // A ticket with a job already started is in flight, and is read with
        // `critical` passing, as its conductor reads it.
        let in_flight_quota = self.store.quota_view(&self.config.quota)?;
        let quota = in_flight_quota.clone().launching();
        let mut out_of_quota_skipped: BTreeMap<String, Vec<(TicketId, Vec<String>)>> =
            BTreeMap::new();
        // The ready tickets no host fits, by the first step none can run,
        // each with why each host cannot (models.md M6); and the fit of each
        // host to a step, read once this tick.
        let mut unfit_tickets: BTreeMap<String, Vec<(TicketId, Vec<String>)>> = BTreeMap::new();
        let mut fits: HashMap<String, Fit> = HashMap::new();
        let in_flight: BTreeSet<TicketId> = candidates
            .iter()
            .map(|(id, host)| (id, host.as_ref()))
            .chain(hosts.iter().map(|(id, host)| (id, host.as_ref())))
            .filter(|(_, host)| host.is_some())
            .map(|(id, _)| *id)
            .collect();
        let mut candidates = candidates.into_iter();
        let mut closes = closing.iter().map(|id| (*id, None));
        let mut seen = BTreeSet::new();
        let mut starting = Vec::new();
        // The tickets with a pass at work or a model job running: each
        // records its own waits, and has no row of the dispatcher's
        // (worker.md section 6b).
        let busy: BTreeSet<TicketId> = state
            .running
            .iter()
            .copied()
            .chain(running_jobs(&self.config, &self.shared))
            .collect();
        // A refused pass cannot consume a job slot. A running pass or one
        // still in its retry delay retains its own waiter.
        let shared = self.shared.clone();
        let forget_waiter = |id: TicketId, on: Option<&str>| {
            if busy.contains(&id) || state.not_before.get(&id).is_some_and(|at| *at > now) {
                return;
            }
            if let Some(host) = on.or_else(|| state.on_host.get(&id).map(String::as_str)) {
                shared.slots(host).forget_job_waiter(id);
            }
            shared
                .slots(crate::store::REVIEW_WORKER)
                .forget_job_waiter(id);
        };
        // Per host, the last ticket in lane order this tick let in to a lane:
        // one refused a lane on that host after it was outranked by it.
        let mut lane_given: BTreeMap<String, (TicketId, LaneKey)> = BTreeMap::new();
        // Why each ticket waits, written once the scan ends.
        let mut rows: Vec<(TicketId, Option<Waiting>)> = Vec::new();
        // A store error ends the scan, not the start of the tickets already
        // let in: each holds a running mark that only its pass clears.
        let scanned = (|| -> Result<(), StoreError> {
            // A parked, held or blocked ticket waits on no limit: it has no
            // row, and a pause gives it none. Launching paused is the first
            // refusal admission meets, so it comes before a host's.
            let paused_row = |id: TicketId| -> Result<Option<Waiting>, StoreError> {
                Ok(match stands_down(&self.store, id, closing.contains(&id))? {
                    true => None,
                    false => Some(Waiting::new(Reason::Paused).holding(taking.contains(&id))),
                })
            };
            while let Some((id, mut host)) = candidates
                .next()
                .or_else(|| {
                    let id = queue.pick_fair(&shares.repos, &repo_lanes)?;
                    Some((id, hosts.get(&id).cloned().flatten()))
                })
                .or_else(|| closes.next())
            {
                if !seen.insert(id) {
                    continue;
                }
                let ticket = self.store.ticket(id)?;
                if ticket.state == TicketState::Closed
                    || !self.config.repos.contains_key(&ticket.repo)
                {
                    continue;
                }
                if state.access_only_repos.contains(&ticket.repo) && !closing.contains(&id) {
                    if !busy.contains(&id) {
                        for on in self.config.hosts.keys() {
                            shared.slots(on).forget_job_waiter(id);
                            if self.store.unfinished_jobs(id)?.is_empty() {
                                self.store.release_claim(id, &holder(on))?;
                            }
                        }
                        shared
                            .slots(crate::store::REVIEW_WORKER)
                            .forget_job_waiter(id);
                        rows.push((
                            id,
                            Some(
                                Waiting::new(Reason::Paused)
                                    .detail(format!("{}: access_only", ticket.repo)),
                            ),
                        ));
                    }
                    continue;
                }
                let is_ready = ready.iter().any(|(ready, _)| ready.id == id);
                // A pass that ended in a wait keeps the row it opened until
                // the time set for its retry, whatever is refused meanwhile
                // (worker.md section 6b).
                let backing_off = state.not_before.get(&id).is_some_and(|at| *at > now);
                let pinned = match host {
                    Some(_) => None,
                    None => pinned(&self.store.lane_records(id)?, &self.config),
                };
                // The repo's `host_for_label` now keeps it off the host it is
                // placed on or holds a claim on (set, or changed, since): it
                // waits there, and its worktree is not moved from under it. A
                // pass already running is not interrupted, and a close runs.
                if !closing.contains(&id)
                    && !busy.contains(&id)
                    && let Some(on) = host.clone().or_else(|| pinned.clone())
                    && self.config.hosts.contains_key(&on)
                    && let Some(why) = kind_rule(&self.config, &ticket)
                        .bars_placed(&on, host_kind(&self.config, &self.shared, &on))
                {
                    if !backing_off {
                        let row = match state.launch_paused(&ticket.repo) {
                            true => paused_row(id)?,
                            false => Some(Waiting::new(Reason::Host).on(&on).detail(&why)),
                        };
                        rows.push((id, row));
                    }
                    forget_waiter(id, Some(&on));
                    unplaced.insert(id, (ticket.repo.clone(), why));
                    continue;
                }
                match pinned.clone() {
                    // Its host left the config: it waits, as on a host that is
                    // down, and is never run here instead.
                    Some(on) if !self.config.hosts.contains_key(&on) => {
                        let why = not_in_hosts(id, &on);
                        if !backing_off {
                            let row = match state.launch_paused(&ticket.repo) {
                                true => paused_row(id)?,
                                false => Some(Waiting::new(Reason::Host).on(&on).detail(&why)),
                            };
                            rows.push((id, row));
                        }
                        forget_waiter(id, Some(&on));
                        unplaced.insert(id, (ticket.repo.clone(), why));
                        continue;
                    }
                    // A close runs whether or not any host could place the
                    // ticket anew: a placed ticket's where it is placed, an
                    // unplaced one's (no worktree to save) on the service
                    // host, or on any connected host listing its repo while
                    // that one is down. A close needs no lane, no fit and no
                    // free host, so a ticket waiting for a lane still closes
                    // (t-830).
                    Some(_) if closing.contains(&id) => {}
                    None if closing.contains(&id) => {
                        let service = self.config.service.host.as_str();
                        let up = |on: &str| {
                            connected(&self.config, &self.shared, on)
                                && serves(&self.config, &self.shared, on, &ticket.repo)
                        };
                        if host.is_none() && !up(service) {
                            host = self.config.hosts.keys().find(|on| up(on)).cloned();
                        }
                    }
                    // A ready ticket that is already placed runs where it is
                    // placed; one no connected host lists is unplaced all the
                    // same.
                    _ if is_ready => {
                        let tiers = self.tiers(&ticket)?;
                        // Fit offers a ticket to a host (models.md M6). A ticket
                        // already placed runs where it is, to park `host_fit` at
                        // the step its host refuses; a close needs no model.
                        let judged = pinned.is_none() && !closing.contains(&id);
                        // A row that does not parse fails the ticket as a pass
                        // error does, before placement reads it as Unread.
                        progress.step(progress::FITTING);
                        if judged
                            && let Err(error @ StoreError::BadEvent { .. }) =
                                self.stop_target(&ticket)
                        {
                            // Inside its retry delay it is not counted again.
                            if !backing_off {
                                super::passes::unread_failed(
                                    &*self.lanes,
                                    &self.shared,
                                    &self.clock,
                                    &self.config,
                                    id,
                                    &error,
                                );
                            }
                            continue;
                        }
                        let mut unfit = |host: &str| match judged {
                            true => self.fit_of(&mut fits, &ticket, tiers, host),
                            false => Fit::Fits,
                        };
                        let placed = placement(
                            &self.store,
                            &self.config,
                            &self.shared,
                            &ticket,
                            &mut unfit,
                        )?;
                        if let Err(Unplaced::NoFit { hosts }) = &placed
                            && let Some(step) = hosts
                                .iter()
                                .map(|(_, step)| *step)
                                .min_by_key(|step| pipeline_rank(*step))
                        {
                            let why = self.unfit_why(&ticket, tiers, hosts, &quota);
                            unfit_tickets
                                .entry(step.to_string())
                                .or_default()
                                .push((id, why));
                        }
                        match placed {
                            Ok(chosen) if pinned.is_none() => host = Some(chosen),
                            Ok(_) => {}
                            Err(why) => {
                                let placed = keys.get(&id).is_some_and(|key| !key.unplaced);
                                if !backing_off {
                                    let row = match state.launch_paused(&ticket.repo) {
                                        true => paused_row(id)?,
                                        false => Some(self.capacity_wait(
                                            why.waiting(placed),
                                            &ticket,
                                            placed,
                                        )),
                                    };
                                    rows.push((id, row));
                                }
                                forget_waiter(id, host.as_deref().or(pinned.as_deref()));
                                unplaced.insert(id, (ticket.repo.clone(), why.to_string()));
                                continue;
                            }
                        }
                    }
                    _ => {}
                }
                // A marked ticket that holds a claim is no ready ticket, so
                // placement says nothing of it: its host is down, or the mark
                // now bars the host it is held on.
                if !is_ready
                    && !closing.contains(&id)
                    && let Some(marked) = &ticket.host_mark
                {
                    let on = host.as_deref().unwrap_or(&self.config.service.host);
                    let down = on == marked
                        && (!connected(&self.config, &self.shared, on)
                            || state.awaiting.contains(on));
                    let why = match mark_bars(&self.config, &self.shared, &ticket, on, false) {
                        Some(bar) => Some(bar),
                        None if down => Some("down".to_string()),
                        None => None,
                    };
                    if let Some(why) = why {
                        let why = format!("held for host {marked}: {why}");
                        unplaced.insert(id, (ticket.repo.clone(), why));
                    }
                }
                // In backoff or paused, nothing starts; the unplaced list above
                // stays current. A ticket in backoff keeps the row its pass
                // wrote; one paused past its retry time waits on the pause.
                if backing_off {
                    if state.launch_paused(&ticket.repo) && !busy.contains(&id) {
                        if let Some(on) = host.as_deref().or(pinned.as_deref()) {
                            shared.slots(on).forget_job_waiter(id);
                        }
                        shared
                            .slots(crate::store::REVIEW_WORKER)
                            .forget_job_waiter(id);
                    }
                    continue;
                }
                if state.launch_paused(&ticket.repo) {
                    forget_waiter(id, host.as_deref().or(pinned.as_deref()));
                    rows.push((id, paused_row(id)?));
                    continue;
                }
                // A ready ticket none of whose next steps' lists has quota to run
                // is not launched: no pass, no lane (`docs/design/models.md`,
                // section 4).
                if is_ready && !closing.contains(&id) {
                    progress.step(progress::QUOTA);
                    let on = host.as_deref().unwrap_or(&self.config.service.host);
                    let started = self.store.jobs(id)?.iter().any(crate::store::Job::started);
                    let view = if started { &in_flight_quota } else { &quota };
                    let out_of_quota = match self.out_of_quota(view, &ticket, on) {
                        Err(error @ StoreError::BadEvent { .. }) => {
                            super::passes::unread_failed(
                                &*self.lanes,
                                &self.shared,
                                &self.clock,
                                &self.config,
                                id,
                                &error,
                            );
                            continue;
                        }
                        other => other?,
                    };
                    if let Some((kind, out)) = out_of_quota {
                        forget_waiter(id, host.as_deref().or(pinned.as_deref()));
                        let waiting = Waiting::new(Reason::NoModel)
                            .on(on)
                            .cause(kind.to_string())
                            .detail(out.join("; "));
                        rows.push((id, Some(waiting)));
                        out_of_quota_skipped
                            .entry(kind.to_string())
                            .or_default()
                            .push((id, out));
                        continue;
                    }
                }
                progress.step(progress::ADMISSION);
                let admitted = match admission(
                    &self.store,
                    &self.config,
                    &*self.lanes,
                    &self.shared,
                    id,
                    host.as_deref(),
                    &mut medians,
                ) {
                    Err(error @ StoreError::BadEvent { .. }) => {
                        super::passes::unread_failed(
                            &*self.lanes,
                            &self.shared,
                            &self.clock,
                            &self.config,
                            id,
                            &error,
                        );
                        continue;
                    }
                    other => other?,
                };
                if let Err(why) = &admitted
                    && !matches!(why, Refusal::PassRunning(_))
                {
                    forget_waiter(id, host.as_deref().or(pinned.as_deref()));
                }
                // A close asks its sleeping machine up too: the worktree it
                // saves is on that disk.
                if let Err(why) = &admitted
                    && closing.contains(&id)
                    && !matches!(why, Refusal::PassRunning(_))
                    && let Some(row) =
                        self.refusal_row(why, id, (&keys, &positions), &lane_given, false)
                    && let Some(row) = self.refused_row(&state, id, row)?
                    && [Reason::HostWaking, Reason::HostSpend].contains(&row.reason)
                {
                    rows.push((id, Some(row)));
                }
                if let Err(why) = &admitted
                    && !closing.contains(&id)
                    && !matches!(why, Refusal::PassRunning(_))
                {
                    // Its own pass, running, records its own waits.
                    let takes = taking.contains(&id);
                    let row = self.refusal_row(why, id, (&keys, &positions), &lane_given, takes);
                    // A lane wait the repo's `host_for_label` kept on one
                    // kind of host says so (worker.md section 6).
                    let rule = kind_rule(&self.config, &ticket);
                    let row = row.map(|row| {
                        self.capacity_wait(
                            kinds::with_lane_note(&rule, row),
                            &ticket,
                            keys.get(&id).is_some_and(|key| !key.unplaced),
                        )
                    });
                    match row {
                        Some(row) => {
                            if let Some(row) = self.refused_row(&state, id, row)? {
                                // The next ticket of this tick counts the
                                // lane this one is to have there.
                                if row.reason == Reason::HostWaking {
                                    write_wait(&self.store, id, Some(&row))?;
                                }
                                rows.push((id, Some(row)));
                            }
                        }
                        None => rows.push((id, None)),
                    }
                }
                if let Ok(on) = &admitted
                    && !closing.contains(&id)
                {
                    if let Some(key) = keys.get(&id) {
                        lane_given.insert(on.clone(), (id, *key));
                    }
                    queue.let_in();
                    // One released counts once its pass takes a lane back.
                    if !released.contains(&id) {
                        shares.take(id, &ticket.repo);
                        if counted.insert(id) {
                            *repo_lanes.entry(ticket.repo.clone()).or_default() += 1;
                        }
                    }
                    // Let in with nothing holding it. The wait its last pass
                    // ended in is over: a ticket holding a lane has no row
                    // while its pass runs (it opens its own if it waits
                    // again, and a job it starts is no wait), and one that
                    // took no lane waits on the tick until its job starts,
                    // now holding one.
                    rows.push((id, admitted_row(&self.store, id, on)?));
                }
                if let Err(why) = admitted {
                    let why = why.to_string();
                    // A ready ticket, or one held and waiting after an unpark,
                    // marked for a host that cannot take it now (its lanes are
                    // full) says so, as one placed nowhere does.
                    let waiting = is_ready || standing(&self.store, id)? == Standing::Waiting;
                    if let (true, Some(marked)) = (waiting, &ticket.host_mark) {
                        let why = format!("held for host {marked}: {why}");
                        unplaced.insert(id, (ticket.repo.clone(), why));
                    }
                    continue;
                }
                // Admitted: its pass starts below even when the release that
                // follows fails, or its running mark would never be cleared.
                starting.push(id);
                // A ready ticket skipped on an earlier tick held `quota:<step>`
                // for want of a launch: it launches now, so it holds nothing,
                // before its pass can hold the condition again for its own wait.
                if !in_flight.contains(&id) {
                    for name in self.store.conditions_held(id)? {
                        if name.starts_with("quota:") {
                            self.store.condition_release(&name, id)?;
                        }
                    }
                }
            }
            Ok(())
        })();
        // Written before the passes start, so a pass's own row comes after.
        progress.step(progress::WAIT_ROWS);
        for (id, row) in rows {
            if busy.contains(&id) {
                continue;
            }
            if let Err(error) = write_wait(&self.store, id, row.as_ref()) {
                eprintln!("yardd: recording why {id} waits: {error}");
            }
        }
        if scanned.is_ok() {
            self.drop_seekers(&closing)?;
        }
        progress.step("launching passes");
        for id in starting {
            if self.start(id) {
                launched.push(id);
            }
        }
        scanned?;
        self.keep_quota(&out_of_quota_skipped, &in_flight)?;
        self.keep_fit(&unfit_tickets)?;
        let mut state = self.shared.lock();
        for (id, (repo, why)) in &unplaced {
            if state.unplaced_logged.insert(*id) {
                (self.unplaced_log)(&format!("yardd: {id} ({repo}) is placed nowhere: {why}"));
            }
        }
        state.unplaced = unplaced;
        Ok(launched)
    }

    /// Attribute only new, unplaced capacity waits; placed rows and history stay intact.
    fn capacity_wait(&self, mut row: Waiting, ticket: &Ticket, placed: bool) -> Waiting {
        if !placed
            && matches!(
                row.reason,
                Reason::LaneCap | Reason::JobCap | Reason::Outranked
            )
        {
            row.host = hosts::sole_host(&self.config, &self.shared, ticket);
        }
        row
    }

    /// Hold no freed build slot for a waiting ticket that cannot start now
    /// (worker.md section 6): one neither in a pass, or let in to one, nor
    /// waiting out its retry time with a lane free on its host.
    fn drop_seekers(&self, closing: &[TicketId]) -> Result<(), StoreError> {
        let hosts = self.config.hosts.keys().map(String::as_str);
        for host in hosts.chain([crate::store::REVIEW_WORKER]) {
            let slots = self.shared.slots(host);
            let seekers = slots.seekers();
            if seekers.is_empty() {
                continue;
            }
            let in_flight = in_flight(&self.store, &self.config, &self.shared, None)?;
            let mut can = BTreeSet::new();
            for id in seekers {
                let ticket = self.store.ticket(id)?;
                let (running, waits) = {
                    let state = self.shared.lock();
                    let now = self.clock.monotonic();
                    let due = state.not_before.get(&id).is_some_and(|at| *at > now);
                    let waits = due && !state.launch_paused(&ticket.repo);
                    (state.running.contains(&id), waits)
                };
                if running {
                    can.insert(id);
                    continue;
                }
                // The review worker has no lanes: the ticket takes one where
                // it is placed.
                let on = placed(&self.store.lane_records(id)?).map(str::to_string);
                let on = on.unwrap_or_else(|| self.config.service.host.clone());
                let lanes = caps(&self.store, &self.config, &self.shared, &on)?.lanes;
                // An urgent ticket that may go over the cap for its slot
                // counts as having a lane (order.md section 4).
                let urgent = urgent::may_go(
                    &self.store,
                    &self.config,
                    &self.shared,
                    &ticket,
                    &on,
                    &in_flight,
                    lanes,
                )?
                .is_some()
                    && !self.shared.lock().launch_paused(&ticket.repo);
                if !(waits || urgent)
                    || ticket.state == TicketState::Closed
                    || stands_down(&self.store, id, closing.contains(&id))?
                {
                    continue;
                }
                let others = in_flight.iter();
                let used = others.filter(|(at, held)| *at == on && held.id != id);
                if urgent || used.count() < lanes as usize {
                    can.insert(id);
                }
            }
            slots.retain_seekers(|id| can.contains(&id));
        }
        Ok(())
    }

    /// The row for a ticket admission refused with `why`: `None` ends its
    /// row (it is stopped, held or blocked). A lane refused on a host this
    /// tick gave a lane to a ticket ahead of it is `outranked` by that
    /// ticket; `takes` whether its claim holds a lane meanwhile.
    fn refusal_row(
        &self,
        why: &Refusal,
        id: TicketId,
        (keys, positions): (&BTreeMap<TicketId, LaneKey>, &BTreeMap<TicketId, usize>),
        lane_given: &BTreeMap<String, (TicketId, LaneKey)>,
        takes: bool,
    ) -> Option<Waiting> {
        let reason = why.reason()?;
        let mut waiting = Waiting::new(reason).detail(why.to_string()).holding(takes);
        if let Some(host) = why.host() {
            waiting = waiting.on(host);
        }
        let key = keys.get(&id);
        let winner = why.host().and_then(|host| lane_given.get(host));
        Some(match (reason, key, winner) {
            (Reason::LaneCap, Some(key), Some((first, ahead))) => {
                // Behind this one with no share, so the share put it ahead.
                // A held ticket has no place here: the share never moved it.
                let by = match (positions.get(first), positions.get(&id)) {
                    (Some(winner), Some(loser)) if winner > loser => "share",
                    _ => ahead.ahead_on(key),
                };
                let mut waiting = waiting.cause(format!("{first} {by}"));
                waiting.reason = Reason::Outranked;
                waiting
            }
            (Reason::LaneCap | Reason::JobCap, key, _) => {
                waiting.cause(placed_word(key.is_some_and(|key| !key.unplaced)))
            }
            _ => waiting,
        })
    }

    /// [`rented_need::refused_row`] over this dispatcher.
    fn refused_row(
        &self,
        state: &State,
        id: TicketId,
        row: Waiting,
    ) -> Result<Option<Waiting>, StoreError> {
        rented_need::refused_row(&self.store, &self.config, &self.shared, state, id, row)
    }

    /// [`lane_keys`] over this dispatcher's store and config.
    pub(super) fn lane_order(
        &self,
        waiting: Vec<(TicketId, Option<String>)>,
        ready: &[(Ticket, crate::store::Effective)],
    ) -> Result<Vec<(TicketId, Option<String>, LaneKey)>, StoreError> {
        ordered_waiters(
            &self.store,
            &self.config,
            Some(&self.shared),
            waiting,
            ready,
        )
    }

    /// Start a pass over a ticket `admit` let in, on its own thread. When
    /// the thread cannot be made, the admission is undone and the ticket
    /// waits as after an error.
    fn start(&mut self, id: TicketId) -> bool {
        let (lanes, shared, clock) = (self.lanes.clone(), self.shared.clone(), self.clock.clone());
        let config = self.config.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("pass {id}"))
            .spawn(move || {
                if let Err(error) = pass(&*lanes, &shared, &clock, &config, id) {
                    eprintln!("yardd: pass over {id}: {error}");
                }
                // The lane is free and the ticket's next step may be due:
                // the next tick need not wait out `tick_secs`.
                shared.wake.raise();
            });
        match spawned {
            Ok(pass) => {
                self.passes.push(pass);
                self.shared.lock().harness_resumed.remove(&id);
                true
            }
            Err(error) => {
                eprintln!("yardd: starting a pass over {id}: {error}");
                let wait = Duration::from_secs(self.config.service.wait_secs);
                let again = self.clock.monotonic() + wait;
                let hosts = self.config.hosts.keys().map(String::as_str);
                for host in hosts.chain([crate::store::REVIEW_WORKER]) {
                    self.shared.slots(host).drop_unstarted(id);
                }
                let mut state = self.shared.lock();
                state.running.remove(&id);
                state.not_before.insert(id, again);
                false
            }
        }
    }
}

/// Lane order shared by dispatch and `ticket ready`, including old slot waits.
pub(super) fn ordered_waiters(
    store: &Store,
    config: &Config,
    shared: Option<&Shared>,
    waiting: Vec<(TicketId, Option<String>)>,
    ready: &[(Ticket, crate::store::Effective)],
) -> Result<Vec<(TicketId, Option<String>, LaneKey)>, StoreError> {
    let mut ordered = lane_keys(store, config, shared, waiting, ready)?;
    ordered.sort_by_key(|(_, _, key)| wait_group(key, key.slot_wait_age));
    Ok(ordered)
}

pub(super) fn wait_group(
    key: &LaneKey,
    age: Option<Duration>,
) -> (u8, Option<std::cmp::Reverse<Duration>>) {
    let group = if !key.not_fix || key.level == Some(crate::types::Priority::Urgent) {
        0
    } else if age.is_some() {
        1
    } else {
        2
    };
    (
        group,
        if group == 1 {
            age.map(std::cmp::Reverse)
        } else {
            None
        },
    )
}

/// `waiting`, the tickets that need a lane to start, in the order lanes
/// go to them (worker.md section 6a): a red main's fix first, urgent
/// tickets included (DECISION-t-863-1), then urgent; then by effective
/// milestone rank for the rest, then
/// `normal` before `low` (order.md section 3); then a ticket already placed, and not
/// parked, ahead of one not yet placed, whether its claim is live or
/// lapsed, the one that has waited longest first (since its last
/// unpark, else its placement); then the unplaced in `waiting`'s own
/// order, which is order.md section 3's. A ticket marked for a host then
/// goes before the unmarked tickets of its level directly ahead of it
/// (DECISION-1102-1). Each with its key, which names
/// why one went before another (section 6b); `ready` gives the ready
/// list's keys.
pub(super) fn lane_keys(
    store: &Store,
    config: &Config,
    shared: Option<&Shared>,
    waiting: Vec<(TicketId, Option<String>)>,
    ready: &[(Ticket, crate::store::Effective)],
) -> Result<Vec<(TicketId, Option<String>, LaneKey)>, StoreError> {
    let effective = store.effective_priorities()?;
    let milestones = store.effective_milestones()?;
    let started = store.started()?;
    let mut keyed = Vec::new();
    for (at, (id, host)) in waiting.into_iter().enumerate() {
        let events = store.lane_records(id)?;
        let placed = pinned(&events, config);
        let resumed = match placed.as_ref() {
            Some(_) if stopped(&events).is_none() => Some(waited_since(&events)),
            _ => None,
        };
        let age = match host.as_deref().or(placed.as_deref()) {
            Some(on) => urgent::wait_age(store, shared, id, on)?
                .filter(|age| *age >= urgent::LONG_SLOT_WAIT),
            None => None,
        };
        let level = effective.get(&id).copied();
        let urgent_at = ready
            .iter()
            .find(|(ticket, _)| ticket.id == id)
            .map(|(_, effective)| effective.urgent_at)
            .unwrap_or_else(|| level.and_then(|level| level.urgent_at));
        let normal = level.is_some_and(|level| level.level == crate::types::Priority::Normal);
        let key = LaneKey {
            level: level.map(|level| level.level),
            not_fix: level.is_none_or(|level| level.fixes_main_at.is_none()),
            fixes_main_at: level.and_then(|level| level.fixes_main_at),
            lead: normal && (resumed.is_some() || started.contains(&id)),
            unplaced: resumed.is_none(),
            resumed,
            at,
            urgent_at,
            milestone: milestones.get(&id).copied().unwrap_or(usize::MAX),
            marked: store.ticket(id)?.host_mark.is_some(),
            id,
            slot_wait_age: age,
        };
        keyed.push((key, (id, host)));
    }
    keyed.sort_by_key(|(key, _)| key.order());
    LaneKey::promote_marked(&mut keyed);
    Ok(keyed
        .into_iter()
        .map(|(key, (id, host))| (id, host, key))
        .collect())
}
