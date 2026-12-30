//! Moving a placed ticket to a free host after a long wait for a lane, a
//! job slot or a build slot (parks.md section 3, "Moved after a lane wait"),
//! and off a host whose own work waits ("Moved for a host's own work").

use std::cmp::Reverse;

use super::hosts::{SlotQueue, slot_queue};
use super::*;
use crate::store::{LaneMove, MoveWhy};

/// The wait row's `detail` of a ticket a move would give work up for.
pub(crate) const NO_SAVE: &str = "not moved: no save after the last job";

/// What one pass reads once: the tickets taking a lane, and those waiting
/// to, per host. A move updates it, so each lane is counted once.
pub(super) struct Plan {
    /// The tickets taking a lane now, each with its host, and the ones this
    /// pass has moved onto a host.
    pub(super) in_flight: Vec<(String, Ticket)>,
    /// The tickets waiting on GitHub's checks without a lane: a sweep of
    /// their repo cannot start beside them.
    released: Vec<(String, Ticket)>,
    /// Per host, the tickets placed there that wait for a lane and can start
    /// this tick, in lane order.
    reserved: BTreeMap<String, Vec<Ticket>>,
    /// What stops a ticket starting this tick.
    gate: Gate,
    /// Per host, the job slots this pass's moves will take there.
    jobs_taken: HashMap<String, usize>,
}

/// The state that keeps a ticket from starting this tick, read once.
struct Gate {
    not_before: HashMap<TicketId, Duration>,
    now: Duration,
    /// The quota a ticket not yet started is read with, and one started.
    launching: crate::ports::job_runner::QuotaView,
    in_flight: crate::ports::job_runner::QuotaView,
}

impl Dispatcher {
    /// Move every ordinary ticket placed on a host whose own work waits,
    /// before its next job or check. One whose pass is running or has a job
    /// is noted in `yielding`: its pass stops before starting another, and a
    /// later tick moves it. One no other host takes now is left to go on.
    pub(super) fn move_for_own_work(&mut self) -> Result<(), StoreError> {
        if self.shared.lock().paused {
            self.shared.lock().yielding.clear();
            return Ok(());
        }
        // Passes read `yielding` while this runs, so a note from the last
        // tick stands until this one has read every ticket.
        let mut noted = BTreeSet::new();
        let mut plan: Option<Plan> = None;
        let hosts: Vec<String> = self.config.host_order().into_iter().cloned().collect();
        for from in &hosts {
            // Claimed there, or ready to be claimed there again, as after
            // an unpark: `stays_movable` keeps only those placed there.
            let mut there: BTreeSet<_> = self.store.held_by(&holder(from))?.into_iter().collect();
            there.extend(self.store.ready_ordered()?.into_iter().map(|(t, _)| t.id));
            for id in there {
                let ticket = self.store.ticket(id)?;
                if self.shared.lock().launch_paused(&ticket.repo)
                    || !self.stays_movable(id, from)?
                    || !super::own_work::own_work_waits(
                        &self.store,
                        &self.config,
                        &self.shared,
                        &ticket,
                        from,
                    )?
                {
                    continue;
                }
                let busy = self.shared.lock().running.contains(&id)
                    || !self.store.unfinished_jobs(id)?.is_empty();
                if !busy && !matches!(self.store.lane_move_saved(id, from), Ok(LaneMove::Ready)) {
                    continue;
                }
                let plan = match &mut plan {
                    Some(plan) => plan,
                    none => none.insert(self.plan()?),
                };
                let Some(to) = self.move_target(&ticket, from, plan, None)? else {
                    continue;
                };
                if busy {
                    noted.insert(id);
                    let _noting = self.shared.noting.lock();
                    let _noting = _noting.unwrap_or_else(std::sync::PoisonError::into_inner);
                    self.shared.lock().yielding.insert(id);
                } else {
                    self.move_to(&ticket, from, to, MoveWhy::OwnWork, plan);
                }
            }
        }
        self.shared.lock().yielding.retain(|id| noted.contains(id));
        Ok(())
    }

    /// Move `ticket` from `from` to `to` for `why`, then [`Self::moved`].
    fn move_to(&self, ticket: &Ticket, from: &str, to: String, why: MoveWhy, plan: &mut Plan) {
        let id = ticket.id;
        match self.store.move_off(id, from, &to, why) {
            Ok(LaneMove::Moved(_)) => {
                // Its place in the build queue it leaves goes with its wait.
                if matches!(why, MoveWhy::OwnWork) {
                    self.shared.slots(from).forget_ticket_place(id);
                }
                self.moved(plan, ticket, from, to);
            }
            Ok(_) => {}
            Err(err) => eprintln!("yardd: moving {id} from {from} to {to}: {err}"),
        }
    }

    /// Move every placed ticket that has waited `service.lane_wait_move_secs`
    /// for a lane or a job slot on its host to the host with the most free
    /// lanes. Runs
    /// before the tick's launch, so the moved ticket is placed on its new
    /// host, claimed and started in the same tick.
    pub(super) fn move_waited(&mut self) -> Result<(), StoreError> {
        let secs = self.config.service.lane_wait_move_secs;
        // Paused, nothing starts: a move would take the ticket's worktree
        // and give it no lane.
        if secs == 0 || self.shared.lock().paused {
            return Ok(());
        }
        let now = self.store.now();
        let long = i64::try_from(secs).unwrap_or(i64::MAX).saturating_mul(1000);
        let mut due: Vec<_> = self
            .store
            .open_waits()?
            .into_iter()
            // Waiting for a lane or a job slot on its host: one wait to an
            // operator, one setting for both (D-1009-1).
            .filter(|wait| {
                matches!(wait.reason.as_str(), "lane_cap" | "job_cap")
                    && wait.cause.as_deref() == Some("placed")
            })
            .filter(|wait| now.0 - wait.since.0 >= long)
            .collect();
        if due.is_empty() {
            return Ok(());
        }
        // The one that has waited longest first.
        due.sort_by_key(|wait| (wait.since, wait.ticket));
        let mut plan: Option<Plan> = None;
        for wait in due {
            let Some(from) = wait.host.as_deref() else {
                continue;
            };
            let id = wait.ticket;
            // A repo paused on its own starts nothing either.
            let repo = self.store.ticket(id)?.repo;
            // A lane-cap display row can hide a build-slot wait, which moves
            // by its own rule (`move_slot_waited`).
            let slot_wait = self.store.slot_wait(id)?;
            if slot_wait.is_some_and(|wait| wait.since_ms.is_some())
                || self.shared.lock().launch_paused(&repo)
                || !self.may_move(id, from)?
            {
                continue;
            }
            // Before any host is looked for: a ticket whose move would give
            // work up says so, however full the other hosts are.
            match self.store.lane_move_saved(id, from) {
                Ok(LaneMove::NoSave) => {
                    if wait.detail.as_deref() != Some(NO_SAVE) {
                        self.store.wait_detail(id, NO_SAVE)?;
                    }
                    continue;
                }
                Ok(_) => {}
                Err(err) => {
                    eprintln!("yardd: reading whether {id} may move from {from}: {err}");
                    continue;
                }
            }
            let ticket = self.store.ticket(id)?;
            let plan = match &mut plan {
                Some(plan) => plan,
                none => none.insert(self.plan()?),
            };
            let Some(to) = self.move_target(&ticket, from, plan, None)? else {
                continue;
            };
            self.move_to(&ticket, from, to, MoveWhy::LaneWait, plan);
        }
        Ok(())
    }

    /// Move every unmarked ticket whose build-slot wait is
    /// [`urgent::LONG_SLOT_WAIT`] old to a host with a shorter queue per
    /// slot, at most once in that time (parks.md section 3, "Moved after a
    /// lane wait").
    pub(super) fn move_slot_waited(&mut self) -> Result<(), StoreError> {
        if self.shared.lock().paused {
            return Ok(());
        }
        let mut due = Vec::new();
        for id in self.store.active_slot_waits()? {
            let history = self.store.history(id)?;
            let Some(from) = placed(&history).map(str::to_string) else {
                continue;
            };
            let age = urgent::wait_age(&self.store, Some(&self.shared), id, &from)?;
            if let Some(age) = age.filter(|age| *age >= urgent::LONG_SLOT_WAIT) {
                due.push((age, id, from));
            }
        }
        // The one that has waited longest first.
        due.sort_by_key(|(age, id, _)| (std::cmp::Reverse(*age), *id));
        let mut plan: Option<Plan> = None;
        for (age, id, from) in due {
            let ticket = self.store.ticket(id)?;
            if self.shared.lock().launch_paused(&ticket.repo)
                || !self.may_move(id, &from)?
                || self.moved_lately(id)?
                || self.waits_for_review_worker(id)?
            {
                continue;
            }
            match self.store.lane_move_saved(id, &from) {
                Ok(LaneMove::NoSave) => {
                    let wait = self.store.open_wait(id)?;
                    if wait.is_some_and(|wait| wait.detail.as_deref() != Some(NO_SAVE)) {
                        self.store.wait_detail(id, NO_SAVE)?;
                    }
                    continue;
                }
                Ok(_) => {}
                Err(err) => {
                    eprintln!("yardd: reading whether {id} may move from {from}: {err}");
                    continue;
                }
            }
            let plan = match &mut plan {
                Some(plan) => plan,
                none => none.insert(self.plan()?),
            };
            // The ticket is one of the queue it leaves.
            let mut left = slot_queue(&self.store, &self.config, &self.shared, &from, id)?;
            left.waiting += 1;
            let Some(to) = self.move_target(&ticket, &from, plan, Some(left))? else {
                continue;
            };
            match self.store.move_after_slot_wait(id, &from, &to, age) {
                Ok(LaneMove::Moved(_)) => {
                    self.shared.slots(&from).forget_ticket_place(id);
                    self.shared.slots(&to).carry_ticket_place(id, age);
                    self.moved(plan, &ticket, &from, to);
                }
                Ok(_) => {}
                Err(err) => eprintln!("yardd: moving {id} from {from} to {to}: {err}"),
            }
        }
        Ok(())
    }

    /// Whether `id` was moved less than [`urgent::LONG_SLOT_WAIT`] ago.
    fn moved_lately(&self, id: TicketId) -> Result<bool, StoreError> {
        let since = self.store.now().0;
        let long = urgent::LONG_SLOT_WAIT.as_millis() as i64;
        Ok(self
            .store
            .events(id)?
            .iter()
            .rev()
            .find(|event| event.name == PLACEMENT_MOVED)
            .is_some_and(|event| since - event.at.0 < long))
    }

    /// Whether the job that waits for a slot ran on the review worker, whose
    /// slots no move of the ticket leaves.
    fn waits_for_review_worker(&self, id: TicketId) -> Result<bool, StoreError> {
        let Some(wait) = self.store.slot_wait(id)? else {
            return Ok(false);
        };
        match self.store.jobs(id)?.iter().find(|job| job.key == wait.job) {
            Some(job) => self.store.job_to_review_worker(job.id),
            None => Ok(false),
        }
    }

    /// `ticket` moved from `from` to `to`: its lane there is counted once,
    /// from here on, and its old worktree goes.
    fn moved(&self, plan: &mut Plan, ticket: &Ticket, from: &str, to: String) {
        let id = ticket.id;
        plan.reserved.entry(from.to_string()).and_modify(|held| {
            held.retain(|other| other.id != id);
        });
        *plan.jobs_taken.entry(to.clone()).or_default() += 1;
        plan.in_flight.push((to, ticket.clone()));
        if connected(&self.config, &self.shared, from)
            && let Err(err) = self.lanes.remove_worktree(from, &ticket.repo, id)
        {
            eprintln!("yardd: removing {id}'s worktree on {from}: {err}");
        }
    }

    /// Whether `id`, waiting for a lane on `from`, is one the "Which
    /// tickets" row moves: open, placed on `from`, a host that is up, with no
    /// host mark, no job running or pending, and not parked, held or blocked.
    fn may_move(&self, id: TicketId, from: &str) -> Result<bool, StoreError> {
        Ok(self.stays_movable(id, from)?
            && !self.shared.lock().running.contains(&id)
            && self.store.unfinished_jobs(id)?.is_empty())
    }

    /// [`Self::may_move`] but for its pass and jobs.
    fn stays_movable(&self, id: TicketId, from: &str) -> Result<bool, StoreError> {
        let ticket = self.store.ticket(id)?;
        if ticket.state != TicketState::Open || ticket.host_mark.is_some() {
            return Ok(false);
        }
        // Never because the host is down (worker.md section 5).
        if !connected(&self.config, &self.shared, from)
            || self.shared.lock().awaiting.contains(from)
        {
            return Ok(false);
        }
        if placed(&self.store.history(id)?) != Some(from) {
            return Ok(false);
        }
        Ok(!stands_down(&self.store, id, false)?)
    }

    /// Read the lanes taken and waited for, once for the pass.
    pub(super) fn plan(&self) -> Result<Plan, StoreError> {
        let (config, shared, store) = (&self.config, &self.shared, &self.store);
        let (not_before, resumed) = {
            let state = shared.lock();
            (state.not_before.clone(), state.harness_resumed.clone())
        };
        let gate = Gate {
            not_before,
            now: self.clock.monotonic(),
            launching: store.quota_view(&config.quota)?.launching(),
            in_flight: store.quota_view(&config.quota)?,
        };
        let in_flight = in_flight(store, config, shared, None)?;
        // The tickets waiting for a lane on the host they are placed on,
        // as the launch lists them.
        let mut waiting: Vec<(TicketId, Option<String>)> = Vec::new();
        for host in config.hosts.keys() {
            for id in store.held_by(&holder(host))? {
                match standing(store, id)? {
                    Standing::Released => {}
                    Standing::Taking if !resumed.contains(&id) => {}
                    _ => waiting.push((id, Some(host.clone()))),
                }
            }
        }
        let ready = store.ready_ordered()?;
        for (ticket, _) in &ready {
            if let Some(on) = pinned(&store.events(ticket.id)?, config) {
                waiting.push((ticket.id, Some(on)));
            }
        }
        let mut reserved: BTreeMap<String, Vec<Ticket>> = BTreeMap::new();
        for (id, host, _) in self.lane_order(waiting, &ready)? {
            let Some(host) = host else { continue };
            let ticket = store.ticket(id)?;
            if self.can_start(&gate, &ticket, &host)? {
                reserved.entry(host).or_default().push(ticket);
            }
        }
        Ok(Plan {
            in_flight,
            released: hosts::released(store, config, None)?,
            reserved,
            gate,
            jobs_taken: HashMap::new(),
        })
    }

    /// Whether `ticket`, placed on `host`, can start there this tick: not
    /// parked, held or blocked, not in the backoff its last pass set, and
    /// with a model entry quota leaves.
    fn can_start(&self, gate: &Gate, ticket: &Ticket, host: &str) -> Result<bool, StoreError> {
        let id = ticket.id;
        if stands_down(&self.store, id, false)?
            || gate.not_before.get(&id).is_some_and(|at| *at > gate.now)
        {
            return Ok(false);
        }
        let events = self.store.history(id)?;
        let started = self.store.jobs(id)?.iter().any(crate::store::Job::started);
        let view = if started {
            &gate.in_flight
        } else {
            &gate.launching
        };
        Ok(self.out_of_quota(view, ticket, &events, host)?.is_none())
    }

    /// The host the "Where it goes" row sends `ticket` to from `from`: a
    /// connected host that lists its repo, has a job slot free, takes it under the host marks,
    /// fits its pipeline, is of the kind `host_for_label` keeps it on, is not refusing on a gauge or on tools, and where
    /// admission would give it a lane once the tickets placed there that can
    /// start have theirs: under the host's lanes, the repo's ceiling and a
    /// sweep's exclusion. The one with the most lanes free then, ties in
    /// config order, a host of a kind the ticket's rule spares only when no
    /// other has one; `None` when no host has one.
    ///
    /// With `shorter_than`, only a host whose build-slot queue per slot is
    /// shorter than it, the shortest first.
    pub(super) fn move_target(
        &self,
        ticket: &Ticket,
        from: &str,
        plan: &Plan,
        shorter_than: Option<SlotQueue>,
    ) -> Result<Option<String>, StoreError> {
        let (config, shared, store) = (&self.config, &self.shared, &self.store);
        let awaiting = shared.lock().awaiting.clone();
        let tiers = self.tiers(ticket)?;
        // A labelled ticket moves only to a host of its kind (worker.md
        // section 6).
        let rule = kind_rule(config, ticket);
        let mut best: Option<((Reverse<SlotQueue>, i64), String)> = None;
        // The best host of a kind the rule spares: taken only when no other
        // host would give the ticket a lane.
        let mut spared: Option<((Reverse<SlotQueue>, i64), String)> = None;
        for host in config.host_order() {
            let kind = host_kind(config, shared, host);
            if host == from
                || !rule.admits(kind)
                || !connected(config, shared, host)
                || awaiting.contains(host)
                || !serves(config, shared, host, &ticket.repo)
                || super::own_work::has_own_work(store, config, shared, ticket, host)?
                || mark_bars(config, shared, ticket, host, false).is_some()
                || shared.slots(host).unread()
                || shared.slots(host).past_a_limit().is_some()
                || self.no_tools(host)
                || self.fit_of(&mut HashMap::new(), ticket, tiers, host) != Fit::Fits
                || !self.can_start(&plan.gate, ticket, host)?
            {
                continue;
            }
            let queue = match shorter_than {
                Some(left) => {
                    let queue = slot_queue(store, config, shared, host, ticket.id)?;
                    if queue >= left {
                        continue;
                    }
                    queue
                }
                None => SlotQueue::default(),
            };
            let lanes = caps(store, config, shared, host)?.lanes;
            // A job slot free there, counting the moves this pass made.
            let jobs = job_caps(store, config, shared, host, lanes)?.cap;
            let jobs_used =
                shared.slots(host).jobs_in_use() + plan.jobs_taken.get(host).copied().unwrap_or(0);
            if jobs.is_some_and(|cap| jobs_used >= cap as usize) {
                continue;
            }
            let lanes = lanes as usize;
            let mut taking = plan.in_flight.clone();
            for own in plan.reserved.get(host).into_iter().flatten() {
                if self.takes_lane(&taking, &plan.released, own, host, lanes) {
                    taking.push((host.clone(), own.clone()));
                }
            }
            if !self.takes_lane(&taking, &plan.released, ticket, host, lanes) {
                continue;
            }
            let used = taking.iter().filter(|(on, _)| on == host).count();
            let free = (lanes - used) as i64;
            let pick = match rule.spares(kind) {
                true => &mut spared,
                false => &mut best,
            };
            let rank = (Reverse(queue), free);
            if pick.as_ref().is_none_or(|(most, _)| rank > *most) {
                *pick = Some((rank, host.clone()));
            }
        }
        Ok(best.or(spared).map(|(_, host)| host))
    }

    /// Whether admission would let `ticket` take a lane on `host` beside
    /// `taking`: a lane free, the repo under its ceiling, and no sweep of
    /// its repo in flight or in the way, the `released` tickets among them.
    fn takes_lane(
        &self,
        taking: &[(String, Ticket)],
        released: &[(String, Ticket)],
        ticket: &Ticket,
        host: &str,
        lanes: usize,
    ) -> bool {
        let used = taking.iter().filter(|(on, _)| on == host).count();
        let ceiling = self
            .config
            .repos
            .get(&ticket.repo)
            .and_then(|repo| repo.lanes);
        used < lanes
            && ceiling.is_none_or(|most| repo_lanes(taking, host, &ticket.repo) < most as usize)
            && !sweep_conflict(
                ticket,
                taking.iter().chain(released).map(|(_, other)| other),
            )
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
