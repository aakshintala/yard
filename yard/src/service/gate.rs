//! The per-host build cap: builds and checks take a slot, and one that finds
//! every slot taken is queued: the pass ends as a wait and asks again on its
//! next pass. The spend brake is checked here too, before each job starts,
//! and so is a stop of the ticket, under the fence the owner's Stop takes
//! ([`Starts`]).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::dispatcher::{Medians, brake, stopped};
use crate::ports::PortError;
use crate::ports::job_runner::{
    JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState, LaneToken, Pick,
};
use crate::service::actor;
use crate::store::{Held, Store, StoreError};
use crate::types::TicketId;

/// The kinds that compile or test, and so take a build slot. A diagnose,
/// review or verify job reads code and takes none.
pub fn takes_a_slot(kind: JobKind) -> bool {
    matches!(kind, JobKind::Build | JobKind::Fix | JobKind::Check)
}

/// The build slots of one host, shared by every pass `yardd` runs there.
pub struct BuildSlots {
    cap: AtomicU32,
    taken: Mutex<Taken>,
    changed: Condvar,
}

#[derive(Default)]
struct Taken {
    /// The keys of the jobs holding a slot.
    keys: HashSet<String>,
    handles: HashMap<JobHandle, String>,
    /// How many starts are waiting for a slot.
    queued: usize,
}

impl BuildSlots {
    pub fn new(cap: u32) -> BuildSlots {
        BuildSlots {
            cap: AtomicU32::new(cap),
            taken: Mutex::new(Taken::default()),
            changed: Condvar::new(),
        }
    }

    /// Change the cap. A job already running keeps its slot; when the cap
    /// rises, waiting jobs may start.
    pub fn set_cap(&self, cap: u32) {
        self.cap.store(cap, Ordering::Relaxed);
        self.changed.notify_all();
    }

    pub fn cap(&self) -> u32 {
        self.cap.load(Ordering::Relaxed)
    }

    /// How many slots are taken.
    pub fn in_use(&self) -> usize {
        self.lock().keys.len()
    }

    /// How many starts are waiting for a slot.
    pub fn queued(&self) -> usize {
        self.lock().queued
    }

    fn lock(&self) -> MutexGuard<'_, Taken> {
        self.taken.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hold a slot for a job an earlier run of the service started and the
    /// store shows unfinished, so a restart starts nothing beside it over
    /// the cap. The slot frees as any other: when a wait sees the job end,
    /// or it is stopped. A start under the same key uses this slot.
    pub fn reserve(&self, key: &str, handle: Option<&JobHandle>) {
        let mut taken = self.lock();
        taken.keys.insert(key.to_string());
        if let Some(handle) = handle {
            taken.handles.insert(handle.clone(), key.to_string());
        }
    }

    /// Take a slot for `key`, waiting at most `bound` for one to free.
    /// False when none freed in time. A key that holds a slot keeps it.
    fn take(&self, key: &str, bound: Duration) -> bool {
        let deadline = Instant::now() + bound;
        let mut taken = self.lock();
        if taken.keys.contains(key) {
            return true;
        }
        taken.queued += 1;
        self.changed.notify_all();
        let mut free = true;
        while taken.keys.len() >= self.cap() as usize {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                free = false;
                break;
            }
            taken = self
                .changed
                .wait_timeout(taken, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        taken.queued -= 1;
        if free {
            taken.keys.insert(key.to_string());
        }
        self.changed.notify_all();
        free
    }

    /// Tie a handle to the key holding a slot, so a wait on it frees the
    /// slot. A key holding none is left as it is.
    fn bind(&self, key: &str, handle: &JobHandle) {
        let mut taken = self.lock();
        if taken.keys.contains(key) {
            taken.handles.insert(handle.clone(), key.to_string());
        }
    }

    /// Stop the job under `key` and free its slot once the runner confirms
    /// the stop. A key holding no slot only stops.
    pub fn stop(&self, jobs: &dyn JobRunner, key: &str) -> Result<(), PortError> {
        jobs.stop(key)?;
        self.free_key(key);
        Ok(())
    }

    /// Free the slot `key` holds, and any handle tied to it.
    pub fn free_key(&self, key: &str) {
        let mut taken = self.lock();
        taken.handles.retain(|_, held| held != key);
        if taken.keys.remove(key) {
            self.changed.notify_all();
        }
    }

    fn free_handle(&self, handle: &JobHandle) {
        let key = self.lock().handles.get(handle).cloned();
        if let Some(key) = key {
            self.free_key(&key);
        }
    }

    /// Block until `what` holds of the slots. For tests that need to know a
    /// start reached the queue.
    #[cfg(test)]
    fn until(&self, what: impl Fn(&Taken) -> bool) {
        let mut taken = self.lock();
        while !what(&taken) {
            taken = self
                .changed
                .wait(taken)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Block until `count` starts wait for a slot.
    #[cfg(test)]
    pub(crate) fn until_queued(&self, count: usize) {
        self.until(|taken| taken.queued == count);
    }
}

/// The fence between the starts of a ticket's jobs and the owner's Stop
/// (`docs/design/console-api.md`, stop-lane), one per ticket: a start holds
/// it shared from its read of the ticket's record until the runner's start
/// returns, and a Stop holds it alone across the transaction that parks the
/// ticket. So a start either reads the park and starts nothing, or its job
/// has started before the park commits, and the Stop's scan for the ticket's
/// jobs, which comes after the commit, finds and stops it.
#[derive(Default)]
pub struct Starts {
    tickets: Mutex<HashMap<TicketId, Fence>>,
    changed: Condvar,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct Fence {
    /// Starts between their read of the record and the runner's answer.
    starting: usize,
    /// A Stop holds the fence.
    stopping: bool,
    /// Stops waiting for those starts.
    waiting: usize,
}

/// A start's hold on its ticket's fence, released when dropped.
pub struct Starting<'a> {
    starts: &'a Starts,
    ticket: TicketId,
}

/// A Stop's hold on its ticket's fence, released when dropped.
pub struct Stopping<'a> {
    starts: &'a Starts,
    ticket: TicketId,
}

impl Starts {
    fn lock(&self) -> MutexGuard<'_, HashMap<TicketId, Fence>> {
        self.tickets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(
        &self,
        tickets: MutexGuard<'a, HashMap<TicketId, Fence>>,
    ) -> MutexGuard<'a, HashMap<TicketId, Fence>> {
        self.changed
            .wait(tickets)
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Hold `ticket`'s fence for a start, once no Stop holds it.
    fn start(&self, ticket: TicketId) -> Starting<'_> {
        let mut tickets = self.lock();
        while tickets.get(&ticket).is_some_and(|fence| fence.stopping) {
            tickets = self.wait(tickets);
        }
        tickets.entry(ticket).or_default().starting += 1;
        Starting {
            starts: self,
            ticket,
        }
    }

    /// Hold `ticket`'s fence for a Stop, once no start of it is under way:
    /// one that read the record has had its job started.
    pub fn stop(&self, ticket: TicketId) -> Stopping<'_> {
        let mut tickets = self.lock();
        tickets.entry(ticket).or_default().waiting += 1;
        self.changed.notify_all();
        while tickets
            .get(&ticket)
            .is_some_and(|fence| fence.starting > 0 || fence.stopping)
        {
            tickets = self.wait(tickets);
        }
        let fence = tickets.entry(ticket).or_default();
        fence.waiting -= 1;
        fence.stopping = true;
        Stopping {
            starts: self,
            ticket,
        }
    }

    fn release(&self, ticket: TicketId, change: impl FnOnce(&mut Fence)) {
        let mut tickets = self.lock();
        if let Some(fence) = tickets.get_mut(&ticket) {
            change(fence);
            if *fence == Fence::default() {
                tickets.remove(&ticket);
            }
        }
        self.changed.notify_all();
    }

    /// Block until a Stop of `ticket` waits on a start of it, or `or` holds.
    /// `or` is read again on each [`Starts::wake`]. For tests that press Stop
    /// while a start is under way.
    #[cfg(test)]
    pub(crate) fn until_a_stop_waits(&self, ticket: TicketId, or: impl Fn() -> bool) {
        let mut tickets = self.lock();
        while !or() && tickets.get(&ticket).is_none_or(|fence| fence.waiting == 0) {
            tickets = self.wait(tickets);
        }
    }

    /// Whether a Stop holds `ticket`'s fence. For tests that look from inside
    /// the Stop's scan.
    #[cfg(test)]
    pub(crate) fn is_stopping(&self, ticket: TicketId) -> bool {
        self.lock().get(&ticket).is_some_and(|fence| fence.stopping)
    }

    /// Wake [`Starts::until_a_stop_waits`] to read its `or` again.
    #[cfg(test)]
    pub(crate) fn wake(&self) {
        let _tickets = self.lock();
        self.changed.notify_all();
    }
}

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        self.starts
            .release(self.ticket, |fence| fence.starting -= 1);
    }
}

impl Drop for Stopping<'_> {
    fn drop(&mut self) {
        self.starts
            .release(self.ticket, |fence| fence.stopping = false);
    }
}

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
/// spend stop with no release after it ([`stopped`]).
pub struct Gated<'a> {
    pub jobs: &'a dyn JobRunner,
    pub slots: &'a BuildSlots,
    pub starts: &'a Starts,
    /// Set `slots`' cap to the host's caps now, the ones `yard status`
    /// reads, before each slot is taken: a ceiling lowered, or a worker that
    /// connected, since the last tick or the pass's start holds at once.
    pub apply_caps: &'a dyn Fn() -> Result<(), StoreError>,
    pub store: &'a Store,
    /// The holder and lease the pass's conductor writes under.
    pub holder: &'a str,
    pub lease: Duration,
    pub queue: Duration,
    pub retry: Duration,
}

impl Gated<'_> {
    /// Stop the ticket at a job boundary when the spend brake says so. The
    /// job the conductor recorded under `key` is ended as not started, so
    /// no unfinished job is left behind the stop.
    fn brake(&self, key: &str, spec: &JobSpec) -> Result<(), PortError> {
        match brake(self.store, spec.ticket, &mut Medians::new()) {
            Ok(false) => Ok(()),
            Ok(true) => {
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
                    .end_unstarted_job(held, key, &format!("not started: {message}"))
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

    /// Fail as a lost claim when the ticket's record shows a park or a spend
    /// stop with no release after it, as the owner's Stop leaves it: the pass
    /// finds the ticket stopped, with no park of its own and no error count.
    fn not_stopped(&self, ticket: TicketId) -> Result<(), PortError> {
        match self.store.events(ticket) {
            Ok(events) if stopped(&events).is_none() => Ok(()),
            Ok(_) => Err(self.lost(ticket)),
            Err(error) => Err(failed(format!("reading the record: {error}"))),
        }
    }

    /// A new lane token for a job of `ticket`, stored under the holder's live
    /// claim on it. The store keeps only its hash; the job gets the token.
    fn lane_token(&self, ticket: TicketId) -> Result<LaneToken, PortError> {
        let token = actor::generate(actor::Kind::Lane)
            .map_err(|_| failed("no random bytes for a lane token".to_string()))?;
        match self
            .store
            .issue_lane_token(ticket, self.holder, &actor::hash(&token))
        {
            Ok(_) => Ok(LaneToken(token)),
            Err(StoreError::ClaimLost { .. }) => Err(self.lost(ticket)),
            Err(error) => Err(failed(format!("minting a lane token: {error}"))),
        }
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
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.jobs.pick(spec)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.launch(key, spec, |spec| self.jobs.start(key, spec))
    }

    fn can_resume(&self, job: &JobHandle) -> bool {
        self.jobs.can_resume(job)
    }

    fn tools(&self, job: &JobHandle) -> Option<crate::worker::protocol::JobTools> {
        self.jobs.tools(job)
    }

    /// Gated as a start is: a resume runs a model too.
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.launch(key, spec, |spec| self.jobs.resume(key, from, spec, prompt))
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        let found = self.jobs.find(key)?;
        if let Some(handle) = &found {
            self.slots.bind(key, handle);
        }
        Ok(found)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.slots.stop(self.jobs, key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        let state = self.jobs.wait(job)?;
        self.slots.free_handle(job);
        Ok(state)
    }

    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        let state = self.jobs.wait_for(job, timeout)?;
        if state.is_some() {
            self.slots.free_handle(job);
        }
        Ok(state)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.jobs.result(job)
    }
}

impl Gated<'_> {
    /// Run `go`, which starts the job `spec` under `key`, past the brake and,
    /// for a kind that takes one, a build slot, then past the ticket's record.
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
        go: impl FnOnce(&JobSpec) -> Result<JobHandle, PortError>,
    ) -> Result<JobHandle, PortError> {
        self.brake(key, spec)?;
        let slot = takes_a_slot(spec.kind);
        if slot {
            (self.apply_caps)()
                .map_err(|error| failed(format!("reading the build cap: {error}")))?;
        }
        if slot && !self.slots.take(key, self.queue) {
            return Err(PortError::RateLimited {
                port: "yardd",
                wait: self.retry,
                message: format!(
                    "queued: all {} build slots are taken, so the {} job waits",
                    self.slots.cap(),
                    spec.kind
                ),
            });
        }
        let started = {
            let _fence = self.starts.start(spec.ticket);
            // A slot may have been waited on: the claim may have gone since.
            let ready = match slot {
                true => self.still_held(spec.ticket),
                false => self.not_stopped(spec.ticket),
            };
            ready.and_then(|()| {
                // Minted only now, past the brake, the slot and the fence: a
                // start refused or queued above leaves no token or audit row.
                let token = self.lane_token(spec.ticket)?;
                go(&JobSpec {
                    token: Some(token),
                    ..spec.clone()
                })
            })
        };
        match started {
            Ok(handle) => {
                self.slots.bind(key, &handle);
                Ok(handle)
            }
            Err(error) => {
                if slot {
                    self.slots.free_key(key);
                }
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    use super::*;
    use crate::ports::job_runner::{JobModel, JobOutput};
    use crate::store::testing::{store, ticket};
    use crate::types::Tier;

    /// Long enough that a queued start in a test waits for the test to free
    /// a slot, not for the bound.
    const FOREVER: Duration = Duration::from_secs(600);

    const HOLDER: &str = "run@h";
    const LEASE: Duration = Duration::from_secs(3600);

    /// Jobs that run until a test ends them, counting how many run at once.
    #[derive(Default)]
    struct Held {
        running: AtomicUsize,
        most: AtomicUsize,
        ended: Mutex<HashSet<String>>,
        changed: Condvar,
        stop_fails: AtomicBool,
    }

    impl Held {
        fn end(&self, key: &str) {
            self.ended.lock().unwrap().insert(key.to_string());
            self.changed.notify_all();
        }

        /// Block until `count` jobs run.
        fn until_running(&self, count: usize) {
            let mut ended = self.ended.lock().unwrap();
            while self.running.load(Ordering::SeqCst) != count {
                ended = self.changed.wait(ended).unwrap();
            }
        }
    }

    impl JobRunner for Held {
        fn pick(&self, spec: &JobSpec) -> Option<Pick> {
            let model = format!("example/{}", spec.kind);
            let family = "example".to_string();
            let provider = format!("model:{model}");
            let chosen = Some(JobModel {
                model,
                family,
                provider,
            });
            Some(Pick {
                chosen,
                skipped: Vec::new(),
                list: Vec::new(),
            })
        }
        fn start(&self, key: &str, _: &JobSpec) -> Result<JobHandle, PortError> {
            let _ended = self.ended.lock().unwrap();
            let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
            self.changed.notify_all();
            Ok(JobHandle(key.to_string()))
        }
        fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
            Ok(Some(JobHandle(key.to_string())))
        }
        fn stop(&self, key: &str) -> Result<(), PortError> {
            if self.stop_fails.load(Ordering::SeqCst) {
                return Err(PortError::Failed {
                    port: "job_runner",
                    message: format!("job {key} still runs"),
                });
            }
            self.end(key);
            Ok(())
        }
        fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
            let mut ended = self.ended.lock().unwrap();
            while !ended.contains(&job.0) {
                ended = self.changed.wait(ended).unwrap();
            }
            self.running.fetch_sub(1, Ordering::SeqCst);
            self.changed.notify_all();
            Ok(JobState::Succeeded)
        }
        fn result(&self, _: &JobHandle) -> Result<JobResult, PortError> {
            Ok(JobResult {
                log: String::new(),
                tokens: None,
                usage: Default::default(),
                output: JobOutput::None,
            })
        }
    }

    fn spec(kind: JobKind) -> JobSpec {
        JobSpec {
            token: None,
            ticket: crate::types::TicketId(1),
            ticket_kind: crate::store::TicketKind::Task,
            kind,
            worktree: PathBuf::from("w"),
            brief: String::new(),
            revision: 1,
            findings: Vec::new(),
            authors: Vec::new(),
            builder: None,
            tier: Tier::Normal,
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
        }
    }

    /// Run `body` with a gate over `jobs` and `slots`, on a store of its
    /// own holding ticket 1, claimed by the gate's holder.
    fn gated<T>(jobs: &Held, slots: &BuildSlots, queue: Duration, body: impl Fn(&Gated) -> T) -> T {
        let (store, _) = store();
        let id = ticket(&store, "t", &[]).id;
        store.claim(id, HOLDER, LEASE).unwrap();
        body(&gate(jobs, slots, &store, queue))
    }

    fn gate<'a>(
        jobs: &'a Held,
        slots: &'a BuildSlots,
        store: &'a Store,
        queue: Duration,
    ) -> Gated<'a> {
        // No test here stops a ticket, so its starts never wait on the fence.
        static STARTS: std::sync::LazyLock<Starts> = std::sync::LazyLock::new(Starts::default);
        Gated {
            jobs,
            slots,
            starts: &STARTS,
            apply_caps: &|| Ok(()),
            store,
            holder: HOLDER,
            lease: LEASE,
            queue,
            retry: Duration::from_secs(60),
        }
    }

    /// Start a job of `kind` under `key` on its own thread and wait for it.
    fn run(
        jobs: &Arc<Held>,
        slots: &Arc<BuildSlots>,
        key: &'static str,
        kind: JobKind,
    ) -> std::thread::JoinHandle<()> {
        let (jobs, slots) = (jobs.clone(), slots.clone());
        std::thread::spawn(move || {
            gated(&jobs, &slots, FOREVER, |gate| {
                let handle = gate.start(key, &spec(kind)).unwrap();
                gate.wait(&handle).unwrap();
            })
        })
    }

    #[test]
    fn a_build_over_the_cap_waits_for_a_slot_and_a_review_does_not() {
        let jobs = Arc::new(Held::default());
        let slots = Arc::new(BuildSlots::new(1));

        let first = run(&jobs, &slots, "b1", JobKind::Build);
        jobs.until_running(1);
        let second = run(&jobs, &slots, "c2", JobKind::Check);
        let review = run(&jobs, &slots, "r3", JobKind::Review);
        // The check reached the queue; the review started beside the build.
        slots.until(|taken| taken.queued == 1);
        jobs.until_running(2);
        assert_eq!(slots.in_use(), 1);
        assert_eq!(slots.queued(), 1);

        jobs.end("b1");
        first.join().unwrap();
        slots.until(|taken| taken.queued == 0 && taken.keys.contains("c2"));
        jobs.end("r3");
        jobs.end("c2");
        second.join().unwrap();
        review.join().unwrap();
        assert_eq!(slots.in_use(), 0);
        assert_eq!(jobs.most.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn raising_the_cap_starts_a_waiting_build_and_stop_frees_a_slot() {
        let jobs = Arc::new(Held::default());
        let slots = Arc::new(BuildSlots::new(0));
        let waiting = {
            let (jobs, slots) = (jobs.clone(), slots.clone());
            std::thread::spawn(move || {
                gated(&jobs, &slots, FOREVER, |gate| {
                    gate.start("b1", &spec(JobKind::Build)).unwrap();
                    gate.stop("b1").unwrap();
                })
            })
        };
        slots.until(|taken| taken.queued == 1);
        assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
        slots.set_cap(1);
        waiting.join().unwrap();
        assert_eq!(slots.in_use(), 0);
    }

    #[test]
    fn a_failed_stop_keeps_the_slot() {
        let jobs = Held::default();
        let slots = BuildSlots::new(1);
        gated(&jobs, &slots, FOREVER, |gate| {
            gate.start("b1", &spec(JobKind::Build)).unwrap();
            jobs.stop_fails.store(true, Ordering::SeqCst);
            assert!(gate.stop("b1").is_err());
            assert_eq!(slots.in_use(), 1);
            jobs.stop_fails.store(false, Ordering::SeqCst);
            gate.stop("b1").unwrap();
            assert_eq!(slots.in_use(), 0);
        });
    }

    #[test]
    fn a_start_with_every_slot_taken_is_queued_and_starts_nothing() {
        let jobs = Held::default();
        let slots = BuildSlots::new(1);
        gated(&jobs, &slots, Duration::from_millis(1), |gate| {
            gate.start("b1", &spec(JobKind::Build)).unwrap();
            let queued = gate.start("c2", &spec(JobKind::Check)).unwrap_err();
            assert!(
                matches!(&queued, PortError::RateLimited { wait, .. } if wait.as_secs() == 60),
                "{queued}"
            );
            assert_eq!(jobs.running.load(Ordering::SeqCst), 1);
            assert_eq!((slots.in_use(), slots.queued()), (1, 0));
            // Only the job that started has a lane token: the queued start,
            // asked again each pass, mints none.
            for _ in 0..3 {
                gate.start("c2", &spec(JobKind::Check)).unwrap_err();
            }
            assert_eq!(gate.store.live_tokens().unwrap().len(), 1);
        });
    }

    #[test]
    fn a_reserved_slot_holds_the_cap_until_its_job_is_seen_to_end() {
        let jobs = Held::default();
        let slots = BuildSlots::new(1);
        // One with a handle, as yardd finds it after a restart.
        slots.reserve("b0", Some(&JobHandle("b0".to_string())));
        gated(&jobs, &slots, Duration::from_millis(1), |gate| {
            assert!(gate.start("c1", &spec(JobKind::Check)).is_err());
            jobs.end("b0");
            jobs.running.fetch_add(1, Ordering::SeqCst);
            gate.wait(&JobHandle("b0".to_string())).unwrap();
            assert_eq!(slots.in_use(), 0);
            gate.start("c1", &spec(JobKind::Check)).unwrap();
        });

        // One with no handle: a start under its key uses the slot, and a
        // find binds the handle so the wait frees it.
        let slots = BuildSlots::new(1);
        slots.reserve("b0", None);
        gated(&jobs, &slots, Duration::from_millis(1), |gate| {
            let found = gate.find("b0").unwrap().unwrap();
            gate.wait(&found).unwrap();
            assert_eq!(slots.in_use(), 0);
            slots.reserve("b5", None);
            gate.start("b5", &spec(JobKind::Build)).unwrap();
            assert_eq!(slots.in_use(), 1);
        });
    }

    #[test]
    fn a_start_whose_claim_was_taken_while_it_queued_starts_nothing() {
        let dir = std::env::temp_dir().join(format!("yard-gate-claim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yard.db");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(
            crate::types::Timestamp(1_000),
        ));
        let store = Store::open(&path, clock.clone()).unwrap();
        let id = ticket(&store, "t", &[]).id;
        store.claim(id, HOLDER, LEASE).unwrap();

        let jobs = Arc::new(Held::default());
        let slots = Arc::new(BuildSlots::new(1));
        slots.reserve("b0", None);
        let queued = {
            let (jobs, slots, path) = (jobs.clone(), slots.clone(), path.clone());
            std::thread::spawn(move || {
                let store = Store::open(&path, clock).unwrap();
                let gate = gate(&jobs, &slots, &store, FOREVER);
                gate.start("c1", &spec(JobKind::Check)).unwrap_err()
            })
        };
        slots.until(|taken| taken.queued == 1);
        store.release_claim(id, HOLDER).unwrap();
        store.claim(id, "other", LEASE).unwrap();
        slots.free_key("b0");

        let lost = queued.join().unwrap();
        assert!(matches!(lost, PortError::ClaimLost { .. }), "{lost:?}");
        assert!(
            lost.to_string().contains("no longer holds the claim"),
            "{lost}"
        );
        assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
        assert_eq!(slots.in_use(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_start_queued_when_the_owner_stops_the_ticket_starts_nothing() {
        let dir = std::env::temp_dir().join(format!("yard-gate-stop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yard.db");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(
            crate::types::Timestamp(1_000),
        ));
        let store = Store::open(&path, clock.clone()).unwrap();
        let id = ticket(&store, "t", &[]).id;
        store.claim(id, HOLDER, LEASE).unwrap();

        let jobs = Arc::new(Held::default());
        let slots = Arc::new(BuildSlots::new(1));
        slots.reserve("b0", None);
        let queued = {
            let (jobs, slots, path) = (jobs.clone(), slots.clone(), path.clone());
            std::thread::spawn(move || {
                let store = Store::open(&path, clock).unwrap();
                let gate = gate(&jobs, &slots, &store, FOREVER);
                gate.start("c1", &spec(JobKind::Check)).unwrap_err()
            })
        };
        slots.until(|taken| taken.queued == 1);
        // The console parks it `stopped` while the start waits on a slot; the
        // claim is still the holder's.
        store
            .append_event(
                id,
                "parked",
                &serde_json::json!({"reason": "stopped", "step": "build", "seen": "", "logs": []}),
            )
            .unwrap();
        slots.free_key("b0");

        let lost = queued.join().unwrap();
        assert!(matches!(lost, PortError::ClaimLost { .. }), "{lost:?}");
        assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
        assert_eq!(slots.in_use(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The gate passes the runner's model through, so a job started behind
    /// it still records the model and family it runs on.
    #[test]
    fn the_gate_reports_the_runner_s_model() {
        let jobs = Held::default();
        let slots = BuildSlots::new(1);
        let model = gated(&jobs, &slots, Duration::ZERO, |gate| {
            gate.pick(&spec(JobKind::Fix))
        });
        assert_eq!(model.unwrap().chosen.unwrap().model, "example/fix");
    }
}
