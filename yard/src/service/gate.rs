//! The per-host build cap: builds and checks take a slot, and one that finds
//! every slot taken waits for one before it starts.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::ports::PortError;
use crate::ports::job_runner::{JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState};

/// The kinds that compile or test, and so take a build slot. A diagnose,
/// review or verify job reads code and takes none.
pub fn takes_a_slot(kind: JobKind) -> bool {
    matches!(kind, JobKind::Build | JobKind::Fix | JobKind::Check)
}

/// The build slots of one host, shared by every pass `yardd` runs there.
pub struct BuildSlots {
    cap: AtomicU32,
    taken: Mutex<Taken>,
    freed: Condvar,
}

#[derive(Default)]
struct Taken {
    /// The keys of the jobs holding a slot.
    keys: HashSet<String>,
    handles: HashMap<JobHandle, String>,
}

impl BuildSlots {
    pub fn new(cap: u32) -> BuildSlots {
        BuildSlots {
            cap: AtomicU32::new(cap),
            taken: Mutex::new(Taken::default()),
            freed: Condvar::new(),
        }
    }

    /// Change the cap. A job already running keeps its slot; when the cap
    /// rises, waiting jobs may start.
    pub fn set_cap(&self, cap: u32) {
        self.cap.store(cap, Ordering::Relaxed);
        self.freed.notify_all();
    }

    pub fn cap(&self) -> u32 {
        self.cap.load(Ordering::Relaxed)
    }

    /// How many slots are taken.
    pub fn in_use(&self) -> usize {
        self.lock().keys.len()
    }

    fn lock(&self) -> MutexGuard<'_, Taken> {
        self.taken.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Block until a slot is free, then take it for `key`.
    fn take(&self, key: &str) {
        let mut taken = self.lock();
        while taken.keys.len() >= self.cap() as usize {
            taken = self
                .freed
                .wait(taken)
                .unwrap_or_else(PoisonError::into_inner);
        }
        taken.keys.insert(key.to_string());
    }

    fn bind(&self, key: &str, handle: &JobHandle) {
        self.lock().handles.insert(handle.clone(), key.to_string());
    }

    fn free_key(&self, key: &str) {
        let mut taken = self.lock();
        taken.handles.retain(|_, held| held != key);
        if taken.keys.remove(key) {
            self.freed.notify_all();
        }
    }

    fn free_handle(&self, handle: &JobHandle) {
        let key = self.lock().handles.get(handle).cloned();
        if let Some(key) = key {
            self.free_key(&key);
        }
    }
}

/// A job runner whose builds and checks never start over the cap. A slot is
/// taken before the job starts and freed when a wait sees it end or it is
/// stopped. A job an earlier pass started, which this pass finds by key,
/// holds no slot here.
pub struct Gated<'a> {
    pub jobs: &'a dyn JobRunner,
    pub slots: &'a BuildSlots,
}

impl JobRunner for Gated<'_> {
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        if !takes_a_slot(spec.kind) {
            return self.jobs.start(key, spec);
        }
        self.slots.take(key);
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
        self.jobs.find(key)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        let stopped = self.jobs.stop(key);
        self.slots.free_key(key);
        stopped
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
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::ports::job_runner::JobOutput;
    use crate::types::TicketId;

    /// Jobs that run until a test ends them, counting how many run at once.
    #[derive(Default)]
    struct Held {
        running: AtomicUsize,
        most: AtomicUsize,
        ended: Mutex<HashSet<String>>,
        changed: Condvar,
    }

    impl Held {
        fn end(&self, key: &str) {
            self.ended.lock().unwrap().insert(key.to_string());
            self.changed.notify_all();
        }
    }

    impl JobRunner for Held {
        fn start(&self, key: &str, _: &JobSpec) -> Result<JobHandle, PortError> {
            let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
            Ok(JobHandle(key.to_string()))
        }
        fn find(&self, _: &str) -> Result<Option<JobHandle>, PortError> {
            Ok(None)
        }
        fn stop(&self, key: &str) -> Result<(), PortError> {
            self.end(key);
            Ok(())
        }
        fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
            let mut ended = self.ended.lock().unwrap();
            while !ended.contains(&job.0) {
                ended = self.changed.wait(ended).unwrap();
            }
            self.running.fetch_sub(1, Ordering::SeqCst);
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
            ticket: TicketId(1),
            kind,
            worktree: PathBuf::from("w"),
            brief: String::new(),
            findings: Vec::new(),
        }
    }

    fn wait_until(what: impl Fn() -> bool) {
        for _ in 0..500 {
            if what() {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("timed out");
    }

    #[test]
    fn a_build_over_the_cap_waits_for_a_slot_and_a_review_does_not() {
        let jobs = Arc::new(Held::default());
        let slots = Arc::new(BuildSlots::new(1));
        let run = |key: &'static str, kind| {
            let (jobs, slots) = (jobs.clone(), slots.clone());
            std::thread::spawn(move || {
                let gated = Gated {
                    jobs: &*jobs,
                    slots: &slots,
                };
                let handle = gated.start(key, &spec(kind)).unwrap();
                gated.wait(&handle).unwrap();
            })
        };

        let first = run("b1", JobKind::Build);
        wait_until(|| slots.in_use() == 1);
        let second = run("c2", JobKind::Check);
        let review = run("r3", JobKind::Review);
        wait_until(|| jobs.running.load(Ordering::SeqCst) == 2);
        std::thread::sleep(Duration::from_millis(20));
        // The review started beside the build; the check did not.
        assert_eq!(jobs.running.load(Ordering::SeqCst), 2);
        assert_eq!(slots.in_use(), 1);

        jobs.end("b1");
        first.join().unwrap();
        wait_until(|| slots.in_use() == 1 && jobs.most.load(Ordering::SeqCst) == 2);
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
                let gated = Gated {
                    jobs: &*jobs,
                    slots: &slots,
                };
                gated.start("b1", &spec(JobKind::Build)).unwrap();
                gated.stop("b1").unwrap();
            })
        };
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
        slots.set_cap(1);
        waiting.join().unwrap();
        assert_eq!(slots.in_use(), 0);
    }
}
