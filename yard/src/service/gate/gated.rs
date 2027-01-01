//! The job runner that starts jobs through the build and job caps.

use super::*;
use crate::ports::job_runner::Fill;
use crate::service::check_machines::{self, Offer, Remote};

/// How long a check a machine could take waits for a build slot between two
/// looks for a free machine.
const REMOTE_LOOK: Duration = Duration::from_secs(30);

/// A job runner whose builds and checks never start over the cap, and that
/// starts no job for a ticket past the spend brake.
///
/// A slot is taken before the job starts and freed when a wait sees it end,
/// or when the runner confirms a stop. A start that finds every slot taken
/// waits at most `queue`, then fails with [`PortError::RateLimited`] for
/// `retry`: the conductor ends the pass as a wait and the next pass renews
/// the claim before it asks again. A start that got a slot checks the claim
/// once more before the job starts, since another holder may have taken the
/// ticket while it was queued.
///
/// Every start, of any kind, reads the ticket's record last, under its
/// ticket's fence in `starts`, and starts nothing when it shows a park or a
/// spend stop with no release after it ([`crate::dispatcher::stopped`]).
pub struct Gated<'a> {
    pub jobs: &'a dyn JobRunner,
    pub slots: &'a BuildSlots,
    /// The review worker's slots, whose job cap a review, behaviour or
    /// verify job sent there counts under (worker.md section 6a); `None`
    /// where no review worker can be, and every job counts under `slots`.
    pub review_slots: Option<&'a BuildSlots>,
    pub starts: &'a Starts,
    /// Set `slots`' cap to the host's caps now, the ones `yard status`
    /// reads, before each slot is taken: a ceiling lowered, or a worker that
    /// connected, since the last tick or the pass's start holds at once.
    pub apply_caps: &'a dyn Fn() -> Result<(), StoreError>,
    /// Clear idle worktrees' build output on the host while its disk is
    /// under `clear_below_gb`, called before a build waits for its slot, so
    /// the disk guard decides on what the clears left (repos.md section 5).
    pub clear: &'a dyn Fn(),
    /// What a build of a ticket needs of the host: its repo's settings.
    pub need: &'a dyn Fn(TicketId) -> Need,
    pub store: &'a Store,
    /// The holder and lease the pass's conductor writes under.
    pub holder: &'a str,
    pub lease: Duration,
    pub queue: Duration,
    pub retry: Duration,
    /// `limits.spend_factor` as the pass began with it (D-265-1).
    pub spend_factor: u32,
    /// The host check (its name, then its host) these jobs run for, when
    /// the pass runs one on another host (repos.md section 2): its jobs
    /// count on that host, and a wait for its slot reads as the check's.
    pub host_check: Option<(&'a str, &'a str)>,
    /// The repo this pass runs for, when launching is paused for it alone:
    /// a job already running finishes, but no job starts after the pause
    /// (settings.md, "A pause for one repo").
    pub paused: &'a dyn Fn() -> Option<String>,
    /// The check machines a whole check may go to when every build slot is
    /// taken (`docs/design/machines.md`); `None` with no rental to ask.
    pub remote: Option<&'a Remote<'a>>,
}

/// The [`Fill`] of a start whose spec is already whole.
fn filled(_: &mut JobSpec) -> Result<(), PortError> {
    Ok(())
}

impl Gated<'_> {
    /// Recheck at the start fence as well as before entering a slot queue.
    fn launch_pause(&self, key: &str, spec: &JobSpec) -> Result<(), PortError> {
        let kind = spec.kind;
        let repo_pause = (self.paused)();
        let access_only = repo_pause
            .as_ref()
            .is_some_and(|repo| repo.ends_with(": access_only"));
        if !access_only
            && self
                .store
                .pause()
                .map_err(|error| failed(format!("reading the global pause: {error}")))?
                .is_some()
        {
            return Err(PortError::RateLimited {
                port: "yardd",
                wait: self.retry,
                message: format!("launching is paused, so the {kind} job waits for `yard resume`"),
                held_by: HeldBy::Paused,
            });
        }
        if let Some(repo) = repo_pause {
            let message = if access_only {
                let message = format!("{repo}; no {kind} job starts");
                self.store
                    .end_unstarted_job(
                        Held {
                            ticket: spec.ticket,
                            holder: self.holder,
                            lease: self.lease,
                        },
                        key,
                        &format!("{NOT_STARTED}{message}"),
                    )
                    .map_err(|error| failed(format!("ending the unstarted job: {error}")))?;
                for slots in [Some(self.slots), self.review_slots].into_iter().flatten() {
                    slots.free_key_reason(key, "access_only");
                    slots.forget_job_waiter(spec.ticket);
                }
                message
            } else {
                format!(
                    "launching is paused for {repo}, so the {kind} job waits for `yard resume --repo {repo}`"
                )
            };
            return Err(PortError::RateLimited {
                port: "yardd",
                wait: self.retry,
                message,
                held_by: HeldBy::RepoPaused(repo),
            });
        }
        Ok(())
    }

    /// Stop the ticket at a job boundary when the spend brake says so. The
    /// job the conductor recorded under `key` is ended as not started, so
    /// no unfinished job is left behind the stop.
    fn brake(&self, key: &str, spec: &JobSpec) -> Result<(), PortError> {
        match brake(
            self.store,
            spec.ticket,
            &mut Medians::new(),
            self.spend_factor,
        ) {
            Ok(false) => Ok(()),
            Ok(true) => {
                // A check that waits for a build slot waits no longer.
                self.slots.free_key_reason(key, "stop");
                let message = format!(
                    "the spend brake stopped {} before its {} job; yard unpark lets it run",
                    spec.ticket, spec.kind
                );
                let held = Held {
                    ticket: spec.ticket,
                    holder: self.holder,
                    lease: self.lease,
                };
                self.store
                    .end_unstarted_job(held, key, &format!("{NOT_STARTED}{message}"))
                    .map_err(|error| failed(format!("ending the stopped job: {error}")))?;
                Err(failed(message))
            }
            Err(error) => Err(failed(format!("the spend brake: {error}"))),
        }
    }

    /// Fail unless the holder still has a live claim on the ticket.
    fn still_held(&self, ticket: TicketId) -> Result<(), PortError> {
        match self.store.holds_claim(ticket, self.holder) {
            Ok(true) => self.not_stopped(ticket),
            Ok(false) => Err(self.lost(ticket)),
            Err(error) => Err(failed(format!("reading the claim: {error}"))),
        }
    }

    /// Whether the record shows `yard job stop` stopped the job under `key`.
    fn job_stopped(&self, spec: &JobSpec, key: &str) -> Result<bool, PortError> {
        let read = |error| failed(format!("reading the job's stop: {error}"));
        let mut stopped = self.store.stopped_job_ids(spec.ticket).map_err(read)?;
        // A check a placement ended takes no slot either (t-1964).
        stopped.extend(self.store.superseded_checks(spec.ticket).map_err(read)?);
        if stopped.is_empty() {
            return Ok(false);
        }
        let jobs = self.store.jobs(spec.ticket).map_err(read)?;
        Ok(jobs
            .iter()
            .any(|job| job.key == key && stopped.contains(&job.id)))
    }

    /// Fail as a lost claim when the ticket's record shows a park or a spend
    /// stop with no release after it, as the owner's Stop leaves it: the pass
    /// finds the ticket stopped, with no park of its own and no error count.
    /// A ticket marked `run` starts no job either (parks.md, "Tickets no
    /// lane works").
    fn not_stopped(&self, ticket: TicketId) -> Result<(), PortError> {
        match self.store.ticket(ticket) {
            Ok(row) if row.run_mark => return Err(self.lost(ticket)),
            Ok(_) => {}
            Err(error) => return Err(failed(format!("reading the ticket: {error}"))),
        }
        match self.store.kept_stop(ticket) {
            Ok(None) => Ok(()),
            Ok(Some(_)) => Err(self.lost(ticket)),
            Err(error) => Err(failed(format!("reading the record: {error}"))),
        }
    }

    /// A new lane token for the job `key` of `ticket`, stored under the
    /// holder's live claim on it and naming the job. The store keeps only its
    /// hash; the job gets the token.
    ///
    /// A review, behaviour review or verify job gets a reviewer job's token
    /// instead (`docs/design/pipeline.md`, section 2): good for `yard job
    /// end` on that job and `yard slot run` for it, and nothing else.
    fn lane_token(
        &self,
        ticket: TicketId,
        key: &str,
        kind: JobKind,
    ) -> Result<LaneToken, PortError> {
        let reviewer = matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify);
        let token_kind = match reviewer {
            true => actor::Kind::Reviewer,
            false => actor::Kind::Lane,
        };
        let token = actor::generate(token_kind)
            .map_err(|_| failed("no random bytes for a lane token".to_string()))?;
        let hash = actor::hash(&token);
        let issued = match reviewer {
            true => self
                .store
                .issue_reviewer_token(ticket, self.holder, &hash, key),
            false => self.store.issue_job_token(ticket, self.holder, &hash, key),
        };
        match issued {
            Ok(_) => Ok(LaneToken(token)),
            Err(StoreError::ClaimLost { .. }) => Err(self.lost(ticket)),
            Err(error) => Err(failed(format!("minting a lane token: {error}"))),
        }
    }

    /// Whether a `kind` job goes to the review worker, as the router reads
    /// review trust now. The launch carries this answer to the router, which
    /// reads trust once and refuses the launch when it reads another
    /// ([`crate::ports::job_runner::remote::REROUTED`]): the slot taken here
    /// is the one of the host the job runs on, or the job does not start.
    fn to_review(&self, kind: JobKind) -> bool {
        self.review_slots.is_some()
            && crate::ports::job_runner::remote::reviews(kind)
            && self.store.review_trusted().unwrap_or(true)
    }

    /// The slots whose job cap a job counts under, by where it goes.
    fn pool(&self, review: bool) -> &BuildSlots {
        match self.review_slots {
            Some(review_slots) if review => review_slots,
            _ => self.slots,
        }
    }

    /// Where `spec`'s ticket stands for a job slot of `host`, and what it
    /// asks.
    fn job_ask(&self, spec: &JobSpec, host: &str) -> Result<(JobAsk, Rank), PortError> {
        let reading = |error: StoreError| failed(format!("reading the ticket's rank: {error}"));
        let effective = self.store.effective_priorities().map_err(reading)?;
        if let Some(found) =
            job_ask_in(self.store, spec.ticket, &effective, host).map_err(reading)?
        {
            return Ok(found);
        }
        // A ticket that is not open: its own level, no mark.
        let ticket = self.store.ticket(spec.ticket).map_err(reading)?;
        let rank = Rank {
            level: ticket.priority,
            not_fix: true,
            fixes_main_at: None,
            urgent_at: None,
            unmarked: true,
            unclaimed: false,
            claimed_at: self.store.claimed_at(spec.ticket).map_err(reading)?,
            ticket: spec.ticket,
        };
        let ask = JobAsk {
            ticket: Some(spec.ticket),
            repo: ticket.repo,
            fix: false,
        };
        Ok((ask, rank))
    }

    /// Where each ticket waiting in `slots` for a job slot stands now, so a
    /// waiter whose ticket was parked, stopped, held, closed or lost its lane
    /// (D-340-2), or whose rank changed, does not keep a free slot from one
    /// that may take it. It is read here, not left to the ticket's next pass:
    /// a held ticket gets none. `host` is the one whose slots they are.
    fn waiters_now(
        &self,
        slots: &BuildSlots,
        own: TicketId,
        host: &str,
    ) -> Result<HashMap<TicketId, Option<(JobAsk, Rank)>>, PortError> {
        let reading = |error: StoreError| failed(format!("reading a waiting ticket: {error}"));
        let waiting = slots.job_waiting();
        let mut now = HashMap::new();
        if waiting.iter().all(|ticket| *ticket == own) {
            return Ok(now);
        }
        let effective = self.store.effective_priorities().map_err(reading)?;
        let paused = self.store.repo_pauses().map_err(reading)?;
        for ticket in waiting.into_iter().filter(|ticket| *ticket != own) {
            // A waiter was refused inside its pass, which held its claim: one
            // with no live claim lost its lane, and one that was stopped, held
            // or closed will not ask again.
            let row = self.store.ticket(ticket).map_err(reading)?;
            let live = self.store.kept_stop(ticket).map_err(reading)?.is_none()
                && !row.run_mark
                && !paused.contains_key(&row.repo)
                && self.store.is_claimed(ticket).map_err(reading)?
                && !self.store.is_held(ticket).map_err(reading)?
                && (self.store.blocker_allows_pass(ticket).map_err(reading)?
                    || self
                        .store
                        .open_blockers(ticket)
                        .map_err(reading)?
                        .is_empty());
            let found = match live {
                true => job_ask_in(self.store, ticket, &effective, host).map_err(reading)?,
                false => None,
            };
            now.insert(ticket, found);
        }
        Ok(now)
    }

    fn lost(&self, ticket: TicketId) -> PortError {
        PortError::ClaimLost {
            port: "yardd",
            message: StoreError::ClaimLost {
                ticket,
                holder: self.holder.to_string(),
            }
            .to_string(),
        }
    }
}

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: "yardd",
        message,
    }
}

impl JobRunner for Gated<'_> {
    fn scrub_handoff(&self, key: &str, form: &str) -> Result<String, PortError> {
        self.jobs.scrub_handoff(key, form)
    }
    fn ended_session_events(
        &self,
        key: &str,
        from: u64,
    ) -> Result<Option<(Vec<serde_json::Value>, bool)>, PortError> {
        self.jobs.ended_session_events(key, from)
    }
    fn await_stop(&self, ticket: TicketId) {
        drop(self.starts.start(ticket));
        self.jobs.await_stop(ticket);
    }

    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.jobs.pick(spec)
    }

    fn check_command(&self) -> Option<Vec<String>> {
        self.jobs.check_command()
    }

    fn slot(&self, key: &str) -> Option<u32> {
        self.slots.number(key)
    }

    fn keep_slot(&self, host: &str, spec: &JobSpec) -> Option<bool> {
        let (ticket, kind) = (spec.ticket, spec.kind);
        let slots = match host {
            crate::store::REVIEW_WORKER => self.review_slots?,
            _ if host == self.host() => self.slots,
            _ => return None,
        };
        // A failed read leaves the cap the slots have.
        if let Err(error) = (self.apply_caps)() {
            eprintln!("yardd: reading the build cap of {host}: {error}");
        }
        // The rank the job's own build or check asks with.
        let mut need = Need {
            first: spec.command.is_some(),
            ..(self.need)(ticket)
        }
        .on_host(self.store, host);
        // With no job slot free its job could not start, so no slot that
        // comes free is held for it.
        need.takes_job = takes_a_job(kind);
        let pool = self.pool(self.to_review(kind));
        let can_start = pool.job_room_now(ticket, &need);
        // Jobs counted on another host's slots are read here alone.
        need.takes_job &= std::ptr::eq(pool, slots);
        let kept = can_start && slots.keep_for(ticket, &need);
        if !kept {
            // It still waits for its job slot, behind the build slot.
            self.slots.keep_job_waiter(ticket);
            if let Some(review) = self.review_slots {
                review.keep_job_waiter(ticket);
            }
        }
        Some(kept)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.start_within(key, spec, self.queue)
    }

    fn start_within(
        &self,
        key: &str,
        spec: &JobSpec,
        bound: Duration,
    ) -> Result<JobHandle, PortError> {
        self.launch(key, spec, bound.min(self.queue), &filled, |spec, route| {
            self.start_here(key, spec, route)
        })
    }

    fn start_filled(
        &self,
        key: &str,
        spec: &JobSpec,
        bound: Option<Duration>,
        fill: &Fill,
    ) -> Result<JobHandle, PortError> {
        let bound = bound.map_or(self.queue, |bound| bound.min(self.queue));
        self.launch(key, spec, bound, fill, |spec, route| {
            self.start_here(key, spec, route)
        })
    }

    fn ends_through_tool(&self, kind: JobKind) -> bool {
        self.jobs.ends_through_tool(kind)
    }

    fn reads_result(&self, kind: JobKind) -> bool {
        self.jobs.reads_result(kind)
    }

    fn hub_answers(&self, job: &JobHandle, within: Duration) -> Result<bool, PortError> {
        self.jobs.hub_answers(job, within)
    }

    fn stop_session(
        &self,
        job: &JobHandle,
        session: &str,
        within: Duration,
    ) -> Result<SessionStop, PortError> {
        self.jobs.stop_session(job, session, within)
    }

    fn can_resume(&self, job: &JobHandle) -> bool {
        check_machines::key_of(&job.0).is_none() && self.jobs.can_resume(job)
    }

    fn recorded_lost(&self, job: &JobHandle) -> bool {
        match check_machines::key_of(&job.0) {
            Some(_) => check_machines::lost(self.store, job),
            None => self.jobs.recorded_lost(job),
        }
    }

    fn supervisor_gone(&self, key: &str) -> bool {
        // A run on a check machine has no supervisor on the host.
        !self.on_machine(key).unwrap_or(false) && self.jobs.supervisor_gone(key)
    }

    fn same_harness(&self, job: &JobHandle, model: &str) -> bool {
        self.jobs.same_harness(job, model)
    }

    fn finished_at(&self, job: &JobHandle) -> Option<crate::types::Timestamp> {
        match check_machines::key_of(&job.0) {
            Some(_) => None,
            None => self.jobs.finished_at(job),
        }
    }

    fn tools(&self, job: &JobHandle) -> Option<crate::worker::protocol::JobTools> {
        match check_machines::key_of(&job.0) {
            Some(_) => None,
            None => self.jobs.tools(job),
        }
    }

    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        self.jobs.recorded_by(kind)
    }

    /// Gated as a start is: a resume runs a model too.
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.launch(key, spec, self.queue, &filled, |spec, route| {
            self.store
                .heed_remover(self.jobs.resume_routed(key, from, spec, prompt, route))
        })
    }

    fn resume_filled(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        fill: &Fill,
    ) -> Result<JobHandle, PortError> {
        self.launch(key, spec, self.queue, fill, |spec, route| {
            let news = spec.lane.news.as_deref().unwrap_or_default();
            self.store
                .heed_remover(self.jobs.resume_routed(key, from, spec, news, route))
        })
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        if self.on_machine(key)? {
            return Ok(Some(check_machines::handle_of(key)));
        }
        let found = self.jobs.find(key)?;
        if let Some(handle) = &found {
            self.slots.bind(key, handle);
            if let Some(review) = self.review_slots {
                review.bind(key, handle);
            }
        }
        Ok(found)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        let name = check_machines::key_of(key).unwrap_or(key);
        if self.on_machine(name)? {
            let rental = self.remote.map(|remote| remote.rental);
            return check_machines::stop(rental, self.store, name);
        }
        self.slots.stop(self.jobs, key)?;
        self.slots.free_test(key);
        if let Some(review) = self.review_slots {
            review.free_key_reason(key, "stop");
        }
        Ok(())
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        if check_machines::key_of(&job.0).is_some() {
            loop {
                if let Some(state) = self.wait_for(job, Duration::from_secs(3600))? {
                    return Ok(state);
                }
            }
        }
        let state = self.store.heed_remover(self.jobs.wait(job))?;
        if self.renew_token(job, state)? {
            return self.wait(job);
        }
        if !self.built_alone(job, state) {
            self.free_handle(job);
            self.slots.end_split(job);
            return Ok(state);
        }
        loop {
            if let Some(state) = self.wait_for(job, Duration::from_secs(3600))? {
                return Ok(state);
            }
        }
    }

    /// A split check's build that passed frees its build slot here, and its
    /// tests start in a test slot once one is free to them, within
    /// `timeout`; the wait goes on to their end (ci-throughput.md section 5).
    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        if let Some(key) = check_machines::key_of(&job.0) {
            return match self.remote {
                Some(remote) => remote.drive(self.store, key, timeout),
                None => check_machines::abandon(self.store, key).map(Some),
            };
        }
        let begun = Instant::now();
        // A worker's runner answers a wait with the error of a result it
        // could not read.
        let waited = self.store.heed_remover(self.jobs.wait_for(job, timeout))?;
        let Some(state) = waited else {
            return Ok(None);
        };
        if self.renew_token(job, state)? {
            return Ok(None);
        }
        self.free_handle(job);
        if !self.built_alone(job, state) {
            self.slots.end_split(job);
            return Ok(Some(state));
        }
        self.start_tests(job, timeout.saturating_sub(begun.elapsed()))?;
        Ok(None)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        match check_machines::key_of(&job.0) {
            Some(_) => check_machines::result(self.store, job),
            None => self.store.heed_remover(self.jobs.result(job)),
        }
    }
}

impl Gated<'_> {
    /// Whether `job` ended in `state` as a split check's build that passed,
    /// whose tests have not started.
    fn built_alone(&self, job: &JobHandle, state: JobState) -> bool {
        state == JobState::Succeeded && self.jobs.awaits_test(job)
    }

    /// Whether the check `job`, which ended a wait in `state`, only wanted a
    /// new lane token to go on, and has it now: its slot stays held.
    fn renew_token(&self, job: &JobHandle, state: JobState) -> Result<bool, PortError> {
        Ok(state == JobState::Failed && self.give_token(job)?)
    }

    /// Mint the check `job` a new lane token when its runner restarted and
    /// lost the one it was launched with (worker.md section 6a). Whether it
    /// needed one. With this holder's claim gone nothing is minted, and the
    /// next holder's wait finds the check as it was.
    fn give_token(&self, job: &JobHandle) -> Result<bool, PortError> {
        if !self.jobs.needs_token(job) {
            return Ok(false);
        }
        let ticket = crate::worker::key_ticket(&job.0)
            .and_then(|ticket| ticket.parse().ok())
            .ok_or_else(|| failed(format!("key {} names no ticket", job.0)))?;
        let token = self.lane_token(ticket, &job.0, JobKind::Check)?;
        self.jobs.give_token(job, token)?;
        Ok(true)
    }

    /// Take a test slot for the split check `job` within `bound` and start
    /// its tests there. While a full pool or a guard holds it the ticket's
    /// wait row names the cause, as a build slot's wait does; at the bound
    /// nothing starts, and the next wait asks again.
    fn start_tests(&self, job: &JobHandle, bound: Duration) -> Result<(), PortError> {
        let (key, need) = self.slots.split_of(job);
        let waited = std::cell::Cell::new(false);
        let noted = |why: &HeldBack| {
            if let Some(ticket) = need.ticket {
                waited.set(true);
                self.note_build_wait(ticket, why);
            }
        };
        let Ok(number) = self.slots.take_test(&key, &need, bound, &noted) else {
            return Ok(());
        };
        if waited.get()
            && let Some(ticket) = need.ticket
            && let Err(error) = self.store.wait_end(ticket)
        {
            eprintln!("yardd: ending {ticket}'s wait: {error}");
        }
        // The check may have been stopped while it waited for the slot.
        if !self.jobs.awaits_test(job) {
            self.slots.free_test(&key);
            return Ok(());
        }
        let started = self
            .give_token(job)
            .and_then(|_| self.jobs.start_test(job, number, self.slots.test_threads()));
        if started.is_err() {
            self.slots.free_test(&key);
        }
        started
    }

    /// Free the slots the job `job` held, on the host and on the review
    /// worker.
    fn free_handle(&self, job: &JobHandle) {
        self.slots.free_handle(job);
        if let Some(review) = self.review_slots {
            review.free_handle(job);
        }
    }

    /// Run `go`, which starts the job `spec` under `key`, past the brake and,
    /// for a model job, a job slot (worker.md section 6a), and for a kind
    /// that takes one, a build slot, then past the ticket's record. A job
    /// slot is never waited for: a job that finds none free fails at once
    /// with [`PortError::RateLimited`] for `retry`, and the pass ends as a
    /// wait, keeping its lane.
    ///
    /// The record is read under the ticket's fence, held until `go` returns,
    /// and the owner's Stop parks the ticket under the same fence, alone
    /// (`service/console/actions.rs`). So one of two orders holds. The read
    /// comes after the park commits: it sees the stop and nothing starts.
    /// Or the read comes before: the job has started before the park
    /// commits, its row was reserved before that under the claim, and the
    /// Stop's scan, which runs after the commit, finds the row and stops the
    /// job by key. No job starts on a ticket once Stop has parked it, and
    /// none started before is missed by its scan.
    fn launch(
        &self,
        key: &str,
        spec: &JobSpec,
        queue: Duration,
        fill: &Fill,
        go: impl FnOnce(&JobSpec, Option<bool>) -> Result<JobHandle, PortError>,
    ) -> Result<JobHandle, PortError> {
        self.launch_pause(key, spec)?;
        self.brake(key, spec)?;
        let slot = takes_a_slot(spec.kind);
        let job = takes_a_job(spec.kind);
        if slot || job {
            (self.apply_caps)()
                .map_err(|error| failed(format!("reading the build cap: {error}")))?;
        }
        // A build slot is waited for first and the job slot taken after it,
        // so a job queued for a build slot holds no job slot while it waits
        // and is not counted as running.
        let held = |held: HeldBack| {
            let held_by = HeldBy::BuildSlot {
                cause: held.cause(),
                detail: held.to_string(),
            };
            let message = match held {
                HeldBack::Full => format!(
                    "queued: all {} build slots are taken, so the {} job waits",
                    self.slots.cap(),
                    spec.kind
                ),
                held => format!("queued: {held}, so the {} job waits", spec.kind),
            };
            PortError::RateLimited {
                port: "yardd",
                wait: self.retry,
                message,
                held_by,
            }
        };
        // A launch that takes no job slot is not asking for one: the ticket
        // stops holding a free job slot from a ticket ranked below it. One
        // that waits for a build slot first is still waiting for a job slot
        // and keeps its place until it gets one or stops waiting (D-340-2).
        if !job {
            self.forget_job_waiter(spec.ticket);
        }
        // While it waits for a build slot the ticket's wait row names what
        // holds it, a new row each time the cause changes (worker.md 6b).
        let waited = std::cell::Cell::new(false);
        let noted = |why: &HeldBack| {
            waited.set(true);
            self.note_build_wait(spec.ticket, why);
        };
        let mut number = None;
        // A split check builds alone in its build slot and tests in a test
        // slot once the build passes, on a host with test slots
        // (ci-throughput.md section 5); the merge step's check runs whole.
        let build_only = slot
            && spec.kind == JobKind::Check
            && spec.command.is_none()
            && self.slots.test_cap() > 0
            && self.jobs.splits_checks();
        if slot {
            check_machines::restore_wait(self.store, self.slots, spec)?;
            // Slots made after the stop, as by a restart, do not know it: the
            // record is read before the key queues. A stop recorded after
            // this read withdraws the key from these slots itself.
            if self.job_stopped(spec, key)? {
                self.slots.withdraw(key);
                self.slots.free_key_reason(key, "stop");
                if let Some(review) = self.review_slots {
                    review.free_key_reason(key, "stop");
                }
                return Err(stopped_job(spec.kind));
            }
            (self.clear)();
            // The merge step's check goes ahead of builds waiting; a ticket
            // marked for this host ahead of unmarked ones of its level.
            let need = Need {
                first: spec.command.is_some(),
                ..(self.need)(spec.ticket)
            }
            .on_host(self.store, self.host());
            let fix_now = &mut |asked: &Need| asked.ticket.is_some_and(|t| (self.need)(t).fix);
            let marks = &mut |asked: &Need| {
                asked.ticket.map(|t| {
                    let now = (self.need)(t).on_host(self.store, self.host());
                    (now.marked, now.level)
                })
            };
            let mut remote = match self.remote {
                Some(remote) if remote.wants(self.store, spec)? => Some(remote),
                _ => None,
            };
            let begun = Instant::now();
            // A check that may go to a machine looks at the slots once, then
            // for a machine, and again every [`REMOTE_LOOK`]; any other
            // waits for its slot in one go.
            let mut looked = false;
            loop {
                let left = queue.saturating_sub(begun.elapsed());
                let slice = match remote {
                    Some(_) if !looked => Duration::ZERO,
                    Some(_) => left.min(REMOTE_LOOK),
                    None => left,
                };
                looked = true;
                match self.slots.take_refreshing_marked(
                    key,
                    slice,
                    &need,
                    &noted,
                    &mut || false,
                    &mut *fix_now,
                    &mut *marks,
                ) {
                    Ok(taken) => {
                        number = Some(taken);
                        break;
                    }
                    Err(HeldBack::Stopped) => return Err(stopped_job(spec.kind)),
                    Err(why) => {
                        if let (Some(machines), HeldBack::Full) = (remote, &why) {
                            match self.send(machines, key, spec, fill)? {
                                Offer::Sent(handle) => return Ok(handle),
                                Offer::Busy => {}
                                Offer::No => remote = None,
                            }
                        }
                        if queue.saturating_sub(begun.elapsed()).is_zero() {
                            if job {
                                self.slots.keep_job_waiter(spec.ticket);
                            }
                            return Err(held(why));
                        }
                    }
                }
            }
        }
        // The slot is the ticket's: what follows is not the build slot's
        // wait, whatever the launch takes.
        if waited.get()
            && let Err(error) = self.store.wait_end(spec.ticket)
        {
            eprintln!("yardd: ending {}'s wait: {error}", spec.ticket);
        }
        let review = job && self.to_review(spec.kind);
        // The route the slot is counted on, which the router must read too.
        let route = (job
            && self.review_slots.is_some()
            && crate::ports::job_runner::remote::reviews(spec.kind))
        .then_some(review);
        let job_slots = self.pool(review);
        if job {
            // The host whose job slots these are, which a ticket's mark is
            // read against.
            let pool_host = match review {
                true => crate::store::REVIEW_WORKER,
                false => self.host(),
            };
            // A host at job cap 0 is draining: its tickets' review-routed
            // jobs wait too, whichever pool counts them (P-9481).
            if review && self.slots.job_cap_is_zero() {
                if slot {
                    self.slots.free_build(key);
                }
                let placed = self
                    .store
                    .is_claimed(spec.ticket)
                    .map_err(|error| failed(format!("reading the claim: {error}")))?;
                return Err(PortError::RateLimited {
                    port: "yardd",
                    wait: self.retry,
                    message: format!(
                        "queued: 0 of 0 job slots, the host is draining, so the {} job waits",
                        spec.kind
                    ),
                    held_by: HeldBy::JobCap {
                        ahead: None,
                        placed,
                        host: self.host().to_string(),
                    },
                });
            }
            let taken = self.job_ask(spec, pool_host).and_then(|(ask, rank)| {
                let now = self.waiters_now(job_slots, spec.ticket, pool_host)?;
                Ok(job_slots.take_job(key, &ask, rank, &now))
            });
            match taken {
                Ok(Ok(())) => {
                    if self.review_slots.is_some() {
                        self.pool(!review).forget_job_waiter(spec.ticket);
                    }
                }
                Ok(Err(full)) => {
                    if slot {
                        self.slots.free_build(key);
                    }
                    let placed = self
                        .store
                        .is_claimed(spec.ticket)
                        .map_err(|error| failed(format!("reading the claim: {error}")))?;
                    let message = match full.cap {
                        Some(cap) => format!(
                            "queued: {} of {cap} job slots are taken or kept for a ticket ahead, so the {} job waits",
                            full.in_use, spec.kind
                        ),
                        None => format!(
                            "queued: a job slot is kept for a ticket ahead, so the {} job waits",
                            spec.kind
                        ),
                    };
                    return Err(PortError::RateLimited {
                        port: "yardd",
                        wait: self.retry,
                        message,
                        held_by: HeldBy::JobCap {
                            ahead: full.ahead,
                            placed,
                            // The pool that refused: the review worker's
                            // when the job goes there, else the ticket's.
                            host: match review {
                                true => crate::store::REVIEW_WORKER.to_string(),
                                false => self.host().to_string(),
                            },
                        },
                    });
                }
                Err(error) => {
                    if slot {
                        self.slots.free_build(key);
                    }
                    return Err(error);
                }
            }
        }
        // The job is let through: what only a starting job reads is read now,
        // outside the fence, so a slow read holds back no Stop.
        let mut spec_filled = spec.clone();
        let filling = fill(&mut spec_filled);
        let spec = &spec_filled;
        let started = filling.and_then(|()| {
            let _fence = self.starts.start(spec.ticket);
            // A slot may have been waited on: the claim may have gone since.
            let ready = match slot {
                true => self.still_held(spec.ticket),
                false => self.not_stopped(spec.ticket),
            };
            // Nor one `yard job stop` stopped since it asked for its slot.
            ready
                .and_then(|()| self.launch_pause(key, spec))
                .and_then(|()| match self.job_stopped(spec, key)? {
                    true => Err(stopped_job(spec.kind)),
                    false => Ok(()),
                })
                .and_then(|()| {
                    // Minted only now, past the brake, the slot and the fence: a
                    // start refused or queued above leaves no token or audit row.
                    let token = self.lane_token(spec.ticket, key, spec.kind)?;
                    go(
                        &JobSpec {
                            token: Some(token),
                            slot: number,
                            // The cap `apply_caps` set above, as placement reads
                            // it: a check divides its host's cores by it.
                            builds: slot.then(|| self.slots.cap()),
                            build_only,
                            ..spec.clone()
                        },
                        route,
                    )
                })
        });
        match started {
            Ok(handle) => {
                // A build slot kept for the ticket is its job's to claim.
                if job {
                    for slots in [Some(self.slots), self.review_slots].into_iter().flatten() {
                        slots.keep_until(spec.ticket, key);
                        slots.bind(key, &handle);
                    }
                }
                self.slots.bind(key, &handle);
                if build_only {
                    self.slots
                        .mark_split(&handle, key, (self.need)(spec.ticket));
                }
                // A job runs: the ticket waits on nothing.
                if let Err(error) = self.store.wait_end(spec.ticket) {
                    eprintln!("yardd: ending {}'s wait: {error}", spec.ticket);
                }
                Ok(handle)
            }
            Err(error) => {
                if slot {
                    self.slots.free_build(key);
                }
                if job {
                    match error {
                        // The launch may have reached the worker before its
                        // connection dropped: the job may run on. Its slot
                        // is kept until the host registers again.
                        PortError::HostDown { .. } => job_slots.retain_job(key),
                        _ => job_slots.free_key(key),
                    }
                }
                Err(match error {
                    // Review trust changed between the gate and the router:
                    // nothing started, and the next pass counts the job on
                    // the host it goes to.
                    PortError::RateLimited {
                        port,
                        message,
                        held_by,
                        ..
                    } if message == crate::ports::job_runner::remote::REROUTED => {
                        PortError::RateLimited {
                            port,
                            wait: self.retry,
                            message,
                            held_by,
                        }
                    }
                    error => error,
                })
            }
        }
    }

    /// A named machine failure reuses the local check's rerun machinery,
    /// only after the gate has obtained its ordinary local build slot.
    fn start_here(
        &self,
        key: &str,
        spec: &JobSpec,
        route: Option<bool>,
    ) -> Result<JobHandle, PortError> {
        let started = match check_machines::rerun(self.store, spec)? {
            Some(first) => self.jobs.rerun_check(key, spec, &first),
            None => self.jobs.start_routed(key, spec, route),
        };
        self.store.heed_remover(started)
    }

    /// Offer the waiting check `spec` to `machines`. One that is sent leaves
    /// the queue for a build slot, holds none, and waits on nothing. It gets
    /// no lane token: nothing on the machine may write to the ticket.
    fn send(
        &self,
        machines: &Remote,
        key: &str,
        spec: &JobSpec,
        fill: &Fill,
    ) -> Result<Offer, PortError> {
        let mut spec = spec.clone();
        fill(&mut spec)?;
        // Read under the ticket's fence just before the run is reserved, as
        // a start on the host reads it (`launch`). The rental and git are
        // asked before it, so a slow answer holds back no Stop.
        let fence = std::cell::RefCell::new(None);
        let ready = || {
            *fence.borrow_mut() = Some(self.starts.start(spec.ticket));
            self.still_held(spec.ticket)?;
            self.launch_pause(key, &spec)?;
            match self.job_stopped(&spec, key)? {
                true => Err(stopped_job(spec.kind)),
                false => Ok(()),
            }
        };
        check_machines::remember_wait(self.store, self.slots, key, &spec)?;
        let offer = machines.offer(self.store, key, &spec, &ready);
        drop(fence);
        let offer = offer.inspect_err(|_| self.slots.free_build(key))?;
        if matches!(offer, Offer::Sent(_)) {
            self.slots.free_key_reason(key, "sent to a check machine");
            self.slots.forget_ticket_place(spec.ticket);
            if let Err(error) = self.store.wait_end(spec.ticket) {
                eprintln!("yardd: ending {}'s wait: {error}", spec.ticket);
            }
        }
        Ok(offer)
    }

    /// Whether the job under `key` was sent to a check machine.
    fn on_machine(&self, key: &str) -> Result<bool, PortError> {
        self.store
            .check_machine_run(key)
            .map(|run| run.is_some())
            .map_err(|error| failed(format!("reading {key}'s check machine: {error}")))
    }

    /// The host the pass runs on, named by its holder.
    fn host(&self) -> &str {
        match self.host_check {
            Some((_, host)) => host,
            None => self.holder.strip_prefix("run@").unwrap_or(self.holder),
        }
    }

    /// Record that `ticket`'s job waits for a build slot, held by `why`, on
    /// the pass's host. A failed write is logged: it never holds the job.
    pub(super) fn note_build_wait(&self, ticket: TicketId, why: &HeldBack) {
        let waiting = match self.host_check {
            Some((check, host)) => Waiting::new(Reason::Merge)
                .on(host)
                .cause("host_check")
                .detail(format!("{check}: {why}")),
            None => Waiting::new(Reason::BuildSlot)
                .on(self.host())
                .cause(why.cause())
                .detail(why.to_string()),
        }
        .holding(true);
        if let Err(error) = crate::dispatcher::write_wait(self.store, ticket, Some(&waiting)) {
            eprintln!("yardd: recording {ticket}'s wait for a build slot: {error}");
        }
    }

    /// The ticket no longer waits for a job slot, on either host.
    fn forget_job_waiter(&self, ticket: TicketId) {
        self.slots.forget_job_waiter(ticket);
        if let Some(review) = self.review_slots {
            review.forget_job_waiter(ticket);
        }
    }
}

/// The start of a job `yard job stop` stopped before it could start.
fn stopped_job(kind: JobKind) -> PortError {
    failed(format!("the {kind} job was stopped"))
}
