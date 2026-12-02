//! The per-host build cap: builds and checks take a slot, and one that finds
//! every slot taken is queued: the pass ends as a wait and asks again on its
//! next pass. The spend brake is checked here too, before each job starts.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::dispatcher::brake;
use crate::ports::PortError;
use crate::ports::job_runner::{JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState};
use crate::store::Store;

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

    fn free_key(&self, key: &str) {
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
}

/// A job runner whose builds and checks never start over the cap, and that
/// starts no job for a ticket past the spend brake.
///
/// A slot is taken before the job starts and freed when a wait sees it end,
/// or when the runner confirms a stop. A start that finds every slot taken
/// waits at most `queue`, then fails with [`PortError::RateLimited`] for
/// `retry`: the conductor ends the pass as a wait and the next pass renews
/// the claim before it asks again. `queue` is under half the lease, so the
/// claim the conductor renewed when it recorded the job is still held when
/// the job starts.
pub struct Gated<'a> {
    pub jobs: &'a dyn JobRunner,
    pub slots: &'a BuildSlots,
    pub store: &'a Store,
    pub queue: Duration,
    pub retry: Duration,
}

impl Gated<'_> {
    /// Stop the ticket at a job boundary when the spend brake says so.
    fn brake(&self, spec: &JobSpec) -> Result<(), PortError> {
        let failed = |message: String| PortError::Failed {
            port: "yardd",
            message,
        };
        match brake(self.store, spec.ticket, &mut None) {
            Ok(false) => Ok(()),
            Ok(true) => Err(failed(format!(
                "the spend brake stopped {} before its {} job; yard unpark lets it run",
                spec.ticket, spec.kind
            ))),
            Err(error) => Err(failed(format!("the spend brake: {error}"))),
        }
    }
}

impl JobRunner for Gated<'_> {
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.brake(spec)?;
        if !takes_a_slot(spec.kind) {
            return self.jobs.start(key, spec);
        }
        if !self.slots.take(key, self.queue) {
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
        match self.jobs.start(key, spec) {
            Ok(handle) => {
                self.slots.bind(key, &handle);
                Ok(handle)
            }
            Err(error) => {
                self.slots.free_key(key);
                Err(error)
            }
        }
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        let found = self.jobs.find(key)?;
        if let Some(handle) = &found {
            self.slots.bind(key, handle);
        }
        Ok(found)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.jobs.stop(key)?;
        self.slots.free_key(key);
        Ok(())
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    use super::*;
    use crate::ports::job_runner::JobOutput;
    use crate::store::testing::{store, ticket};

    /// Long enough that a queued start in a test waits for the test to free
    /// a slot, not for the bound.
    const FOREVER: Duration = Duration::from_secs(600);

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
                output: JobOutput::None,
            })
        }
    }

    fn spec(kind: JobKind) -> JobSpec {
        JobSpec {
            ticket: crate::types::TicketId(1),
            kind,
            worktree: PathBuf::from("w"),
            brief: String::new(),
            findings: Vec::new(),
        }
    }

    /// Run `body` with a gate over `jobs` and `slots`, on a store of its
    /// own holding ticket 1.
    fn gated<T>(jobs: &Held, slots: &BuildSlots, queue: Duration, body: impl Fn(&Gated) -> T) -> T {
        let (store, _) = store();
        ticket(&store, "t", &[]);
        let gate = Gated {
            jobs,
            slots,
            store: &store,
            queue,
            retry: Duration::from_secs(60),
        };
        body(&gate)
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
}
