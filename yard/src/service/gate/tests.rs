use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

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
    /// Every start fails as the worker's connection dropping under it.
    down: AtomicBool,
    heads: Mutex<Vec<Option<crate::types::CommitSha>>>,
    /// The slot each start was given, by key.
    slots: Mutex<Vec<(String, Option<u32>)>>,
    builds: Mutex<Vec<Option<u32>>>,
    reruns: Mutex<Vec<crate::ports::job_runner::CheckRerun>>,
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
    fn rerun_check(
        &self,
        key: &str,
        spec: &JobSpec,
        first: &crate::ports::job_runner::CheckRerun,
    ) -> Result<JobHandle, PortError> {
        self.reruns.lock().unwrap().push(first.clone());
        self.start(key, spec)
    }

    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        let model = format!("example/{}", spec.kind);
        let family = "example".to_string();
        let provider = format!("model:{model}");
        let chosen = Some(JobModel {
            model,
            family,
            provider,
            harness: None,
        });
        Some(Pick {
            paces: Vec::new(),
            chosen,
            skipped: Vec::new(),
            list: Vec::new(),
            marked: Vec::new(),
            harness_gap: false,
        })
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(PortError::HostDown {
                host: "lane-host".to_string(),
            });
        }
        let _ended = self.ended.lock().unwrap();
        self.heads.lock().unwrap().push(spec.head.clone());
        self.slots
            .lock()
            .unwrap()
            .push((key.to_string(), spec.slot));
        self.builds.lock().unwrap().push(spec.builds);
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
    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        if timeout.is_zero() && !self.ended.lock().unwrap().contains(&job.0) {
            return Ok(None);
        }
        self.wait(job).map(Some)
    }
    fn result(&self, _: &JobHandle) -> Result<JobResult, PortError> {
        Ok(JobResult {
            log: String::new(),
            tokens: None,
            usage: Default::default(),
            output: JobOutput::None,
            errors: None,
            cut: false,
        })
    }
}

pub(crate) fn spec(kind: JobKind) -> JobSpec {
    JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket: crate::types::TicketId(1),
        ticket_kind: crate::store::TicketKind::Task,
        kind,
        worktree: PathBuf::from("w"),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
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

fn gate<'a>(jobs: &'a Held, slots: &'a BuildSlots, store: &'a Store, queue: Duration) -> Gated<'a> {
    // No test here stops a ticket, so its starts never wait on the fence.
    static STARTS: std::sync::LazyLock<Starts> = std::sync::LazyLock::new(Starts::default);
    Gated {
        jobs,
        slots,
        review_slots: None,
        starts: &STARTS,
        apply_caps: &|| Ok(()),
        clear: &|| {},
        need: &|_| Need::default(),
        store,
        holder: HOLDER,
        lease: LEASE,
        queue,
        retry: Duration::from_secs(60),
        spend_factor: crate::config::Limits::DEFAULT.spend_factor,
        host_check: None,
        remote: None,
        paused: &|| None,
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
fn a_job_end_waits_for_the_stop_record_before_reading_it() {
    let starts = Starts::default();
    let id = crate::types::TicketId(1);
    let stop = starts.stop(id);
    let returned = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let jobs = Held::default();
            let slots = BuildSlots::new(1);
            let (store, _) = store();
            let mut gate = gate(&jobs, &slots, &store, FOREVER);
            gate.starts = &starts;
            gate.await_stop(id);
            returned.store(true, Ordering::SeqCst);
            starts.wake();
        });
        starts.until_a_start_waits(id, || returned.load(Ordering::SeqCst));
        let premature = returned.load(Ordering::SeqCst);
        drop(stop);
        reader.join().unwrap();
        assert!(
            !premature,
            "job end read the stop record before Stop returned"
        );
        assert!(returned.load(Ordering::SeqCst));
    });
}

#[test]
fn a_build_over_the_cap_waits_for_a_slot_and_a_review_does_not() {
    let jobs = Arc::new(Held::default());
    let slots = Arc::new(BuildSlots::new(1));

    let first = run(&jobs, &slots, "b1", JobKind::Check);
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
    slots.until(|taken| taken.queued == 0 && taken.keys.contains_key("c2"));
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
                gate.start("b1", &spec(JobKind::Check)).unwrap();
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
fn a_review_launched_through_the_gate_keeps_the_head_it_names() {
    let jobs = Held::default();
    let slots = BuildSlots::new(1);
    gated(&jobs, &slots, FOREVER, |gate| {
        let head = crate::types::CommitSha("abc123".to_string());
        let review = JobSpec {
            models: None,
            head: Some(head.clone()),
            ..spec(JobKind::Review)
        };
        gate.start("r1", &review).unwrap();
        assert_eq!(*jobs.heads.lock().unwrap(), [Some(head)]);
    });
}

/// The gate gives the slot numbers; which checkout a number runs in is the
/// live runner's, tested in `two_checks_at_once_run_in_their_slots_own_checkouts`.
#[test]
fn two_checks_at_once_get_different_slots_and_a_later_one_reuses_a_freed_one() {
    let jobs = Held::default();
    let slots = BuildSlots::new(2);
    gated(&jobs, &slots, FOREVER, |gate| {
        gate.start("c1", &spec(JobKind::Check)).unwrap();
        gate.start("c2", &spec(JobKind::Check)).unwrap();
        // A build job takes no build slot, and is given none.
        gate.start("b3", &spec(JobKind::Build)).unwrap();
        assert_eq!((gate.slot("c1"), gate.slot("c2")), (Some(1), Some(2)));
        gate.stop("c1").unwrap();
        gate.start("c4", &spec(JobKind::Check)).unwrap();
        assert_eq!(gate.slot("c4"), Some(1));
        let given = jobs.slots.lock().unwrap().clone();
        assert_eq!(
            given,
            [
                ("c1".to_string(), Some(1)),
                ("c2".to_string(), Some(2)),
                ("b3".to_string(), None),
                ("c4".to_string(), Some(1)),
            ]
        );
    });
}

#[test]
fn a_checks_slot_number_is_kept_when_it_takes_the_slot_and_dropped_when_it_frees() {
    #[derive(Default)]
    struct Rows(Mutex<Vec<(String, u32)>>);
    impl HoldLedger for Rows {
        fn kept(&self, hold: &crate::store::SlotHold) -> Result<(), String> {
            self.0.lock().unwrap().push((hold.key.clone(), hold.slot));
            Ok(())
        }
        fn claimed(&self, _: &str, _: Option<u32>) -> Result<(), String> {
            Ok(())
        }
        fn dropped(&self, key: &str) {
            self.0.lock().unwrap().retain(|(held, _)| held != key);
        }
    }
    let rows = Arc::new(Rows::default());
    let jobs = Held::default();
    let slots = BuildSlots::new(2);
    slots.keep_in("lane-host", rows.clone());
    gated(&jobs, &slots, FOREVER, |gate| {
        gate.start("c1", &spec(JobKind::Check)).unwrap();
        gate.start("c2", &spec(JobKind::Check)).unwrap();
        gate.start("b3", &spec(JobKind::Build)).unwrap();
        let kept = rows.0.lock().unwrap().clone();
        assert_eq!(kept, [("c1".to_string(), 1), ("c2".to_string(), 2)]);
        gate.stop("c1").unwrap();
        assert_eq!(*rows.0.lock().unwrap(), [("c2".to_string(), 2)]);
    });
}

/// A check that waits through takes that run out of their bound, and
/// gets its slot on a later one, has waited from its first, not from the
/// last (repos.md section 6).
#[test]
fn a_wait_recorded_for_a_check_is_all_of_it_across_takes_that_ran_out() {
    #[derive(Default)]
    struct Waits(Mutex<Vec<(String, i64)>>);
    impl HoldLedger for Waits {
        fn kept(&self, _: &crate::store::SlotHold) -> Result<(), String> {
            Ok(())
        }
        fn claimed(&self, _: &str, _: Option<u32>) -> Result<(), String> {
            Ok(())
        }
        fn dropped(&self, _: &str) {}
        fn waited(&self, key: &str, waited_ms: i64) {
            self.0.lock().unwrap().push((key.to_string(), waited_ms));
        }
    }
    let waits = Arc::new(Waits::default());
    let slots = BuildSlots::new(1);
    slots.keep_in("lane-host", waits.clone());
    assert_eq!(slots.take("b1", Duration::ZERO, &need("r", 0, 0)), Ok(1));
    let bound = Duration::from_millis(150);
    // Two takes run out of their bound: the check is held back twice.
    for _ in 0..2 {
        assert_eq!(
            slots.take("c2", bound, &need("r", 0, 0)),
            Err(HeldBack::Full)
        );
    }
    slots.free_key("b1");
    assert_eq!(slots.take("c2", bound, &need("r", 0, 0)), Ok(1));
    let waited = waits.0.lock().unwrap().clone();
    assert_eq!(waited.len(), 2, "{waited:?}");
    assert_eq!(waited[0].0, "b1");
    // Each failed take waited its whole bound before it gave up, so the
    // wait is at least both, though the take that won took no time.
    assert!(waited[1].1 >= 300, "{waited:?}");
}

#[test]
fn a_failed_stop_keeps_the_slot() {
    let jobs = Held::default();
    let slots = BuildSlots::new(1);
    gated(&jobs, &slots, FOREVER, |gate| {
        gate.start("b1", &spec(JobKind::Check)).unwrap();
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
        gate.start("b1", &spec(JobKind::Check)).unwrap();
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
        let tokens = gate.store.live_tokens().unwrap();
        assert_eq!(tokens.len(), 1);
        // The token names the job it was minted for, so `yard job end`
        // takes that job's key from it and no other.
        assert_eq!(tokens[0].scope, serde_json::json!({"job": "b1"}));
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
    let dir = crate::testing::temp_path("gate-claim");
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
    let dir = crate::testing::temp_path("gate-stop");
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

/// parks.md, "Tickets no lane works": once a ticket is marked `run`, the
/// gate starts no job of it, of any kind, though the pass began before
/// the mark.
#[test]
fn a_ticket_marked_run_starts_no_job_of_any_kind() {
    let jobs = Held::default();
    let slots = BuildSlots::new(4);
    let (store, _) = store();
    let id = ticket(&store, "t", &[]).id;
    store.set_run_mark(id, false, "surveyor").unwrap();
    // The pass's claim is live: only the mark can stop each start. (A
    // close claim is the one the mark leaves alone.)
    store.claim_for_close(id, HOLDER, LEASE).unwrap();
    assert!(store.holds_claim(id, HOLDER).unwrap());
    let gate = gate(&jobs, &slots, &store, FOREVER);
    for kind in [
        JobKind::Diagnose,
        JobKind::Questions,
        JobKind::Build,
        JobKind::Check,
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Fix,
        JobKind::Verify,
    ] {
        let lost = gate.start("k", &spec(kind)).unwrap_err();
        assert!(
            matches!(lost, PortError::ClaimLost { .. }),
            "{kind}: {lost:?}"
        );
    }
    assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
    assert_eq!(slots.in_use(), 0);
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

/// A host of 30 GB whose floor is 3 GB, with `avail_mb` available and
/// `free_gb` free on its lanes disk, whose floor is 20 GB.
fn reading(avail_mb: u64, free_gb: u64) -> Gauges {
    Gauges {
        disks: vec![crate::gauges::DiskGauge {
            path: "/w".to_string(),
            free_gb,
            min_free_gb: 20,
            lanes: true,
            unreadable: false,
        }],
        memory: Some(crate::gauges::Memory {
            total_mb: 30_000,
            avail_mb,
        }),
        mem_pressure: None,
        min_avail_mem_pct: 10,
        max_mem_pressure: None,
        ..Default::default()
    }
}

fn need(repo: &str, mem_mb: u64, disk_gb: u64) -> Need {
    Need {
        ticket: Some(TicketId(1)),
        repo: repo.to_string(),
        builds: None,
        mem_mb,
        disk_gb,
        hold_secs: None,
        claim_within: None,
        fix: false,
        first: false,
        test_mem_mb: 0,
        test_disk_gb: 0,
        ..Need::default()
    }
}

/// A clear of a repo's cache may wait on a worker whose reader needs the
/// slots' lock to deliver the reply: the lock is free while it runs, and
/// no build of the repo takes a slot meanwhile.
#[test]
fn a_cache_clear_holds_no_lock_and_keeps_builds_of_its_repo_out() {
    let slots = BuildSlots::new(3);
    let cleared = slots.while_no_build_of("a/b", || {
        // A heartbeat's reading, as the worker's reader sets it.
        slots.set_gauges(None);
        assert!(matches!(
            slots.take("same", Duration::ZERO, &need("a/b", 0, 0)),
            Err(HeldBack::Clearing { .. })
        ));
        slots.take("other", Duration::ZERO, &need("c/d", 0, 0))
    });
    assert_eq!(cleared, Ok(Ok(1)));
    assert_eq!(
        slots.take("same", Duration::ZERO, &need("a/b", 0, 0)),
        Ok(2)
    );
    // A build of the repo holding a slot refuses the clear.
    assert_eq!(slots.while_no_build_of("a/b", || ()), Err(1));
}

/// A slot is given only once its hold is stored: a failed write leaves
/// the slot free and the build waiting.
#[test]
fn a_slot_is_not_given_while_its_hold_cannot_be_kept() {
    struct Refusing(std::sync::atomic::AtomicBool);
    impl HoldLedger for Refusing {
        fn kept(&self, _: &crate::store::SlotHold) -> Result<(), String> {
            match self.0.load(Ordering::SeqCst) {
                true => Err("database or disk is full".to_string()),
                false => Ok(()),
            }
        }
        fn claimed(&self, _: &str, _: Option<u32>) -> Result<(), String> {
            Ok(())
        }
        fn dropped(&self, _: &str) {}
    }
    let ledger = Arc::new(Refusing(std::sync::atomic::AtomicBool::new(true)));
    let slots = BuildSlots::new(2);
    slots.keep_in("host", ledger.clone());
    let held = slots
        .take("b", Duration::ZERO, &need("a/b", 0, 0))
        .unwrap_err();
    assert!(matches!(held, HeldBack::Unkept { .. }), "{held:?}");
    assert_eq!((slots.in_use(), slots.number("b")), (0, None));
    ledger.0.store(false, Ordering::SeqCst);
    assert_eq!(slots.take("b", Duration::ZERO, &need("a/b", 0, 0)), Ok(1));
}

#[test]
fn a_build_needing_more_memory_than_is_available_waits_and_starts_when_it_is() {
    let slots = Arc::new(BuildSlots::new(2));
    // 8 GB plus the 3 GB floor is 11 GB; 6 GB is available.
    slots.set_gauges(Some(reading(6_000, 100)));
    let waiting = {
        let slots = slots.clone();
        std::thread::spawn(move || slots.take("b1", FOREVER, &need("big", 8_000, 0)))
    };
    slots.until_queued(1);
    assert_eq!(slots.in_use(), 0);
    slots.set_gauges(Some(reading(12_000, 100)));
    assert_eq!(waiting.join().unwrap(), Ok(1));
    assert_eq!(slots.in_use(), 1);
}

#[test]
fn two_builds_admitted_at_once_against_memory_for_one_start_one_and_hold_the_other() {
    let slots = Arc::new(BuildSlots::new(2));
    slots.set_gauges(Some(reading(12_000, 100)));
    let together = Arc::new(std::sync::Barrier::new(2));
    let takes: Vec<_> = ["b1", "b2"]
        .into_iter()
        .map(|key| {
            let (slots, together) = (slots.clone(), together.clone());
            std::thread::spawn(move || {
                together.wait();
                slots.take(key, Duration::from_millis(200), &need("big", 8_000, 0))
            })
        })
        .collect();
    let results: Vec<_> = takes.into_iter().map(|take| take.join().unwrap()).collect();
    assert_eq!(
        results.iter().filter(|result| result.is_ok()).count(),
        1,
        "{results:?}"
    );
    assert!(
        results
            .iter()
            .any(|result| matches!(result, Err(HeldBack::Memory { .. }))),
        "{results:?}"
    );
    assert_eq!(slots.in_use(), 1);
    // The promise is dropped when the build ends: the other fits then.
    let started = ["b1", "b2"]
        .into_iter()
        .zip(&results)
        .find(|(_, result)| result.is_ok())
        .unwrap()
        .0;
    let freed = slots.number(started);
    slots.free_key(started);
    // The freed slot's number goes to the next build: the one that waited.
    let other = if started == "b1" { "b2" } else { "b1" };
    assert_eq!(
        slots
            .take(other, Duration::ZERO, &need("big", 8_000, 0))
            .ok(),
        freed
    );
}

#[test]
fn a_build_waits_for_its_disk_need_over_the_lanes_disk_floor() {
    let slots = BuildSlots::new(2);
    // 57 GB plus the 20 GB floor is 77 GB; 100 GB is free, for one.
    slots.set_gauges(Some(reading(20_000, 100)));
    assert_eq!(slots.take("b1", Duration::ZERO, &need("big", 0, 57)), Ok(1));
    assert!(matches!(
        slots.take("b2", Duration::ZERO, &need("big", 0, 57)),
        Err(HeldBack::Disk {
            have_gb: 43,
            need_gb: 77
        })
    ));
    // A build that needs no disk is held by nothing but the slots.
    assert_eq!(
        slots.take("b3", Duration::ZERO, &need("small", 0, 0)),
        Ok(2)
    );
}

#[test]
fn a_merge_check_takes_the_next_free_slot_ahead_of_a_build_waiting_first() {
    let slots = Arc::new(BuildSlots::new(1));
    assert_eq!(slots.take("b1", Duration::ZERO, &need("r", 0, 0)), Ok(1));
    let build = {
        let slots = slots.clone();
        std::thread::spawn(move || slots.take("b2", FOREVER, &need("r", 0, 0)))
    };
    slots.until(|taken| taken.queued == 1);
    let merge = {
        let slots = slots.clone();
        let check = Need {
            first: true,
            ..need("r", 0, 0)
        };
        std::thread::spawn(move || slots.take("m1", FOREVER, &check))
    };
    slots.until(|taken| taken.queued == 2);

    slots.free_key("b1");
    assert_eq!(merge.join().unwrap(), Ok(1));
    assert_eq!(slots.queued(), 1, "the build still waits");
    slots.free_key("m1");
    assert_eq!(build.join().unwrap(), Ok(1));
}

/// order.md, Amendment 2026-12-12: a red main's fix goes ahead of a merge
/// check too; the check's reserved slot is not kept from it.
#[test]
fn a_red_mains_fix_takes_the_next_free_slot_ahead_of_a_merge_check() {
    let slots = Arc::new(BuildSlots::new(1));
    assert_eq!(slots.take("b1", Duration::ZERO, &need("r", 0, 0)), Ok(1));
    let merge = {
        let slots = slots.clone();
        let check = Need {
            first: true,
            ..need("r", 0, 0)
        };
        std::thread::spawn(move || slots.take("m1", FOREVER, &check))
    };
    slots.until(|taken| taken.queued == 1);
    let fix = {
        let slots = slots.clone();
        let fix = Need {
            fix: true,
            ..need("r", 0, 0)
        };
        std::thread::spawn(move || slots.take("f1", FOREVER, &fix))
    };
    slots.until(|taken| taken.queued == 2);

    slots.free_key("b1");
    assert_eq!(fix.join().unwrap(), Ok(1));
    assert_eq!(slots.queued(), 1, "the merge check still waits");
    slots.free_key("f1");
    assert_eq!(merge.join().unwrap(), Ok(1));
}

/// A build is a red main's fix as of when a slot frees, not as of when
/// it began to wait: a mark cleared, or main gone green, puts it back
/// behind a fix, and a mark set since takes it ahead of a plain build.
#[test]
fn a_waiting_build_is_a_fix_as_of_when_the_slot_frees() {
    // (marked when it began to wait, marked later, the one that wins)
    for (was, now, winner) in [(true, false, "other"), (false, true, "waiter")] {
        let slots = Arc::new(BuildSlots::new(1));
        assert_eq!(slots.take("b1", Duration::ZERO, &need("r", 0, 0)), Ok(1));
        let marked = Arc::new(AtomicBool::new(was));
        let waiter = {
            let (slots, marked) = (slots.clone(), marked.clone());
            std::thread::spawn(move || {
                let first = Need {
                    fix: was,
                    ticket: Some(TicketId(1)),
                    ..need("r", 0, 0)
                };
                slots.take_refreshing(
                    "waiter",
                    FOREVER,
                    &first,
                    &|_| {},
                    &mut || false,
                    &mut |asked| {
                        asked.ticket != Some(TicketId(1)) && was
                            || asked.ticket == Some(TicketId(1)) && marked.load(Ordering::SeqCst)
                    },
                )
            })
        };
        slots.until(|taken| taken.queued == 1);
        // The other is a fix throughout when the waiter's mark clears,
        // and a plain build when the waiter's mark is set.
        let other = {
            let slots = slots.clone();
            let marked = marked.clone();
            let second = Need {
                fix: was,
                ticket: Some(TicketId(2)),
                ..need("r", 0, 0)
            };
            std::thread::spawn(move || {
                slots.take_refreshing(
                    "other",
                    FOREVER,
                    &second,
                    &|_| {},
                    &mut || false,
                    &mut |asked| {
                        asked.ticket != Some(TicketId(1)) && was
                            || asked.ticket == Some(TicketId(1)) && marked.load(Ordering::SeqCst)
                    },
                )
            })
        };
        slots.until(|taken| taken.queued == 2);
        // The slot frees at once after the mark changes: nothing waits
        // for a once-a-second refresh in between.
        marked.store(now, Ordering::SeqCst);
        slots.free_key("b1");
        slots.until(|taken| taken.keys.len() == 1);
        let held = slots.lock().keys.keys().next().cloned().unwrap();
        assert_eq!(held, winner, "marked {was} then {now}");
        slots.free_key(&held);
        waiter.join().unwrap().unwrap();
        other.join().unwrap().unwrap();
    }
}

/// t-686: a refresh that read the mark while the slot was full and applies
/// it after the slot freed must not stand in for the read at the free.
#[test]
fn a_stale_refresh_does_not_hand_the_freed_slot_to_the_wrong_waiter() {
    let slots = Arc::new(BuildSlots::new(1));
    slots.set_refresh(Duration::from_millis(100));
    assert_eq!(slots.take("b1", Duration::ZERO, &need("r", 0, 0)), Ok(1));
    let marked = Arc::new(AtomicBool::new(false));
    let other_in = Arc::new(AtomicBool::new(false));
    let other_go = Arc::new(AtomicBool::new(false));
    let other_calls = Arc::new(AtomicUsize::new(0));
    let waiter_go = Arc::new(AtomicBool::new(false));
    let waiter = {
        let (slots, marked, waiter_go) = (slots.clone(), marked.clone(), waiter_go.clone());
        std::thread::spawn(move || {
            let first = Need {
                ticket: Some(TicketId(1)),
                ..need("r", 0, 0)
            };
            slots.take_refreshing(
                "waiter",
                FOREVER,
                &first,
                &|_| {},
                &mut || false,
                &mut |asked| {
                    let now = asked.ticket == Some(TicketId(1)) && marked.load(Ordering::SeqCst);
                    // Once marked, the waiter's refresh waits for the other's.
                    while now && !waiter_go.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    now
                },
            )
        })
    };
    slots.until(|taken| taken.queued == 1);
    let other = {
        let (slots, marked) = (slots.clone(), marked.clone());
        let (other_in, other_go) = (other_in.clone(), other_go.clone());
        let calls = other_calls.clone();
        std::thread::spawn(move || {
            let second = Need {
                ticket: Some(TicketId(2)),
                ..need("r", 0, 0)
            };
            // The first refresh with the slot full (after 100 ms) reads
            // the mark unset, then is slow to apply what it read.
            let stale = AtomicBool::new(false);
            slots.take_refreshing(
                "other",
                FOREVER,
                &second,
                &|_| {},
                &mut || false,
                &mut |asked| {
                    let call = calls.fetch_add(1, Ordering::SeqCst);
                    if call < 2 {
                        if call == 0 {
                            stale.store(marked.load(Ordering::SeqCst), Ordering::SeqCst);
                        }
                        other_in.store(true, Ordering::SeqCst);
                        while !other_go.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        return asked.ticket == Some(TicketId(1)) && stale.load(Ordering::SeqCst);
                    }
                    asked.ticket == Some(TicketId(1)) && marked.load(Ordering::SeqCst)
                },
            )
        })
    };
    slots.until(|taken| taken.queued == 2);
    let began = Instant::now();
    while !other_in.load(Ordering::SeqCst) {
        assert!(began.elapsed() < Duration::from_secs(20), "no refresh");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Now the mark is set and the slot frees, while that read is out.
    marked.store(true, Ordering::SeqCst);
    slots.free_key("b1");
    other_go.store(true, Ordering::SeqCst);
    // The marked waiter waits until the other has read again after the
    // free (its third read); no clock decides it. Without the re-read
    // the other claims the slot, so stop waiting once it holds one.
    let began = Instant::now();
    while other_calls.load(Ordering::SeqCst) < 3 && slots.lock().keys.is_empty() {
        assert!(began.elapsed() < Duration::from_secs(20), "no re-read");
        std::thread::sleep(Duration::from_millis(5));
    }
    waiter_go.store(true, Ordering::SeqCst);
    slots.until(|taken| taken.keys.len() == 1);
    let held = slots.lock().keys.keys().next().cloned().unwrap();
    assert_eq!(held, "waiter", "marked false then true");
    slots.free_key(&held);
    waiter.join().unwrap().unwrap();
    other.join().unwrap().unwrap();
}

/// t-686: a read that began first but applies after a newer read has been
/// applied is dropped: it must not overwrite the newer mark.
#[test]
fn an_older_read_applied_after_a_newer_one_is_dropped() {
    let slots = Arc::new(BuildSlots::new(1));
    slots.set_refresh(Duration::from_millis(100));
    assert_eq!(slots.take("b1", Duration::ZERO, &need("r", 0, 0)), Ok(1));
    let in_read = Arc::new(AtomicBool::new(false));
    let go = Arc::new(AtomicBool::new(false));
    // The newest read begun by the time the older read is out: a read
    // applied after it began after the older read (t-721).
    let begun = Arc::new(AtomicU64::new(0));
    // Set by the older waiter's next read, which starts only after its
    // slow read has applied or been dropped; it then waits for `check`.
    let next_read = Arc::new(AtomicBool::new(false));
    let check = Arc::new(AtomicBool::new(false));
    // Set once a newer read has applied: from then the newer waiter's own
    // reads wait for `check`, so only the guard can keep its mark set.
    let freeze = Arc::new(AtomicBool::new(false));
    // Set when the newer waiter's read is held by `freeze`: every read it
    // began earlier has then applied, so none can repair the mark later.
    let held_back = Arc::new(AtomicBool::new(false));
    let older = {
        let (slots, in_read) = (slots.clone(), in_read.clone());
        let (go, begun) = (go.clone(), begun.clone());
        let (next_read, check) = (next_read.clone(), check.clone());
        std::thread::spawn(move || {
            let first = Need {
                ticket: Some(TicketId(2)),
                ..need("r", 0, 0)
            };
            let inner = slots.clone();
            slots.take_refreshing(
                "older",
                FOREVER,
                &first,
                &|_| {},
                &mut || false,
                &mut |asked| {
                    let newer = asked.ticket == Some(TicketId(1));
                    if newer && !in_read.load(Ordering::SeqCst) {
                        // Its first read of the newer waiter reads the
                        // mark unset and returns it late.
                        begun.store(inner.lock().reads_begun, Ordering::SeqCst);
                        in_read.store(true, Ordering::SeqCst);
                        while !go.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        return false;
                    }
                    // Every later read sees the mark, as the newer does.
                    if newer && go.load(Ordering::SeqCst) && !next_read.swap(true, Ordering::SeqCst)
                    {
                        while !check.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    }
                    newer
                },
            )
        })
    };
    slots.until(|taken| taken.queued == 1);
    let newer = {
        let (slots, freeze, check) = (slots.clone(), freeze.clone(), check.clone());
        let held_back = held_back.clone();
        std::thread::spawn(move || {
            let second = Need {
                ticket: Some(TicketId(1)),
                ..need("r", 0, 0)
            };
            slots.take_refreshing(
                "newer",
                FOREVER,
                &second,
                &|_| {},
                &mut || false,
                &mut |asked| {
                    while freeze.load(Ordering::SeqCst) && !check.load(Ordering::SeqCst) {
                        held_back.store(true, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    asked.ticket == Some(TicketId(1))
                },
            )
        })
    };
    let began = Instant::now();
    while !in_read.load(Ordering::SeqCst) {
        assert!(began.elapsed() < Duration::from_secs(20), "no read");
        std::thread::sleep(Duration::from_millis(5));
    }
    // The newer waiter's read that began after the older one applies.
    let after = begun.load(Ordering::SeqCst);
    let began = Instant::now();
    while slots.lock().reads_applied <= after {
        assert!(began.elapsed() < Duration::from_secs(20), "no newer read");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(slots.lock().waiting.get("newer").is_some_and(|w| w.fix));
    freeze.store(true, Ordering::SeqCst);
    let began = Instant::now();
    while !held_back.load(Ordering::SeqCst) {
        assert!(began.elapsed() < Duration::from_secs(20), "no held read");
        std::thread::sleep(Duration::from_millis(5));
    }
    go.store(true, Ordering::SeqCst);
    // The older read's next read begins only after the slow read applied
    // (or was dropped); the newer mark must stand at that point.
    let began = Instant::now();
    while !next_read.load(Ordering::SeqCst) {
        assert!(began.elapsed() < Duration::from_secs(20), "no next read");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        slots.lock().waiting.get("newer").is_some_and(|w| w.fix),
        "an older read overwrote the newer mark"
    );
    check.store(true, Ordering::SeqCst);
    slots.free_key("b1");
    slots.until(|taken| taken.keys.len() == 1);
    let held = slots.lock().keys.keys().next().cloned().unwrap();
    assert_eq!(held, "newer");
    slots.free_key(&held);
    newer.join().unwrap().unwrap();
    older.join().unwrap().unwrap();
}

#[test]
fn a_repo_at_its_build_ceiling_leaves_a_slot_for_another_repo() {
    let slots = BuildSlots::new(2);
    let large = Need {
        builds: Some(1),
        ..need("large", 0, 0)
    };
    assert_eq!(slots.take("l1", Duration::ZERO, &large), Ok(1));
    assert!(matches!(
        slots.take("l2", Duration::ZERO, &large),
        Err(HeldBack::RepoFull { builds: 1, .. })
    ));
    assert_eq!(
        slots.take("s1", Duration::ZERO, &need("small", 0, 0)),
        Ok(2)
    );
}

/// The clear runs before a check waits for its slot, and the disk guard
/// then decides on the reading it left; a review takes no slot and clears
/// nothing.
#[test]
fn a_check_clears_idle_worktrees_before_it_waits_on_the_disk() {
    let jobs = Held::default();
    let slots = BuildSlots::new(2);
    slots.set_gauges(Some(reading(20_000, 10)));
    let (store, _) = store();
    let id = ticket(&store, "t", &[]).id;
    store.claim(id, HOLDER, LEASE).unwrap();
    let calls = std::cell::Cell::new(0);
    let clear = || {
        calls.set(calls.get() + 1);
        slots.freed(15_000_000_000);
    };
    let gate = Gated {
        clear: &clear,
        need: &|_| need("small", 0, 0),
        ..gate(&jobs, &slots, &store, Duration::ZERO)
    };
    gate.start("r1", &spec(JobKind::Review)).unwrap();
    assert_eq!(calls.get(), 0);
    gate.start("c1", &spec(JobKind::Check)).unwrap();
    assert_eq!(calls.get(), 1);
}

/// Bytes freed are added to the reading in force, so a newer heartbeat is
/// not written over, and parts of a GB are kept until they make one.
#[test]
fn freed_bytes_add_to_the_latest_reading_and_keep_their_fractions() {
    let slots = BuildSlots::new(1);
    slots.set_gauges(Some(reading(20_000, 15)));
    slots.set_gauges(Some(reading(20_000, 5)));
    slots.freed(600_000_000);
    assert_eq!(slots.gauges().unwrap().disks[0].free_gb, 5);
    slots.freed(600_000_000);
    assert_eq!(slots.gauges().unwrap().disks[0].free_gb, 6);
    slots.set_gauges(Some(reading(20_000, 9)));
    slots.freed(400_000_000);
    assert_eq!(slots.gauges().unwrap().disks[0].free_gb, 9);
}

/// A worker that registered and has sent no reading yet: no build
/// starts, whatever it needs, until the first reading arrives.
#[test]
fn a_host_with_no_reading_since_its_worker_registered_starts_no_build() {
    let slots = Arc::new(BuildSlots::new(2));
    slots.set_gauges(Some(reading(1_000, 5)));
    slots.await_gauges();
    assert!(slots.unread());
    assert_eq!(
        slots.take("b1", Duration::ZERO, &need("small", 0, 0)),
        Err(HeldBack::Unread)
    );
    let waiting = {
        let slots = slots.clone();
        std::thread::spawn(move || slots.take("b2", FOREVER, &need("small", 0, 0)))
    };
    slots.until_queued(1);
    slots.set_gauges(Some(reading(20_000, 100)));
    assert_eq!(waiting.join().unwrap(), Ok(1));
    assert!(!slots.unread());
}

/// A build found again after a restart keeps its repo and its promises:
/// the repo's ceiling and the host's memory count it.
#[test]
fn a_reserved_build_keeps_its_repo_ceiling_and_memory_promise() {
    let slots = BuildSlots::new(2);
    slots.set_gauges(Some(reading(12_000, 100)));
    let large = Need {
        builds: Some(1),
        ..need("large", 8_000, 0)
    };
    slots.reserve_with("l1", None, large.clone());
    assert!(matches!(
        slots.take("l2", Duration::ZERO, &large),
        Err(HeldBack::RepoFull { builds: 1, .. })
    ));
    // 12 GB, less the 8 GB promised, is under 2 GB and the 3 GB floor.
    assert!(matches!(
        slots.take("s1", Duration::ZERO, &need("small", 2_000, 0)),
        Err(HeldBack::Memory { .. })
    ));
    slots.free_key("l1");
    // The held one ended: a check still waiting would have its memory kept.
    slots.free_key("l2");
    assert_eq!(
        slots.take("s1", Duration::ZERO, &need("small", 2_000, 0)),
        Ok(1)
    );
}

#[test]
fn a_host_past_a_guard_starts_no_build_and_notes_the_ticket() {
    let slots = BuildSlots::new(2);
    slots.set_gauges(Some(reading(20_000, 10)));
    assert!(matches!(
        slots.take("b1", Duration::ZERO, &need("small", 0, 0)),
        Err(HeldBack::Guard {
            limit: Limit::Disk,
            ..
        })
    ));
    assert_eq!(
        slots.guarded(Limit::Disk),
        Some(BTreeSet::from([TicketId(1)]))
    );
    assert_eq!(slots.guarded(Limit::Memory), None);
    slots.set_gauges(Some(reading(20_000, 30)));
    assert_eq!(
        slots.take("b1", Duration::ZERO, &need("small", 0, 0)),
        Ok(1)
    );
}

mod jobs;
mod machines;
mod order;
mod slot_wakes;
mod test_slots;

/// A global pause lets a running build finish but holds its next job, even
/// when the repo is paused too; resuming each pause releases only its hold.
#[test]
fn a_global_pause_between_two_jobs_holds_the_second_until_resume() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    let (store, _) = store();
    let ticket = ticket(&store, "t", &[]).id;
    store.claim(ticket, HOLDER, LEASE).unwrap();
    let repo_paused = std::cell::Cell::new(true);
    let ask = || repo_paused.get().then(|| "acme/widgets".to_string());
    let gated = Gated {
        paused: &ask,
        ..gate(&jobs, &slots, &store, FOREVER)
    };
    let run = store.start_run(ticket, "lane-host").unwrap();
    repo_paused.set(false);
    let build = store.new_job(run, ticket, JobKind::Build).unwrap();
    gated
        .start(
            &build.key,
            &JobSpec {
                ticket,
                ..spec(JobKind::Build)
            },
        )
        .unwrap();
    let check = store.new_job(run, ticket, JobKind::Check).unwrap();
    let second = JobSpec {
        ticket,
        ..spec(JobKind::Check)
    };
    // A pause that arrives after the check takes its build slot must also
    // hold the launch, and release the slot for another ticket.
    let pause_at_start = |_: &mut JobSpec| {
        store
            .set_pause(&crate::store::Pause {
                by: "owner".into(),
                reason: None,
                since: crate::types::Timestamp(0),
            })
            .unwrap();
        Ok(())
    };
    assert!(matches!(
        gated.start_filled(&check.key, &second, None, &pause_at_start),
        Err(PortError::RateLimited {
            held_by: HeldBy::Paused,
            ..
        })
    ));
    assert_eq!(jobs.running.load(Ordering::SeqCst), 1);
    assert_eq!(
        slots.in_use(),
        0,
        "the paused check releases its build slot"
    );
    store.clear_pause().unwrap();
    store
        .set_pause(&crate::store::Pause {
            by: "owner".into(),
            reason: None,
            since: crate::types::Timestamp(0),
        })
        .unwrap();
    repo_paused.set(true);
    match gated.start(&check.key, &second) {
        Err(PortError::RateLimited {
            held_by, message, ..
        }) => {
            assert_eq!(held_by, HeldBy::Paused);
            assert!(message.contains("`yard resume`"));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(jobs.running.load(Ordering::SeqCst), 1);
    store.clear_pause().unwrap();
    assert!(matches!(
        gated.start(&check.key, &second),
        Err(PortError::RateLimited {
            held_by: HeldBy::RepoPaused(_),
            ..
        })
    ));
    repo_paused.set(false);
    gated
        .start(&check.key, &second)
        .expect("resume lets the check start");
    assert_eq!(jobs.running.load(Ordering::SeqCst), 2);
}

#[test]
fn a_check_queued_for_a_build_slot_does_not_start_after_pause() {
    let dir = crate::testing::TempDir::new("gate", "pause-queued");
    let database = dir.path().join("yard.db");
    let clock: Arc<dyn crate::ports::clock::Clock> = Arc::new(
        crate::ports::clock::fake::FakeClock::new(crate::types::Timestamp(1_000)),
    );
    let store = Store::open(&database, clock.clone()).unwrap();
    let id = ticket(&store, "queued check", &[]).id;
    store.claim(id, HOLDER, LEASE).unwrap();
    let jobs = Held::default();
    let slots = BuildSlots::new(1);
    slots.reserve("full", None);
    std::thread::scope(|scope| {
        let task = scope.spawn(|| {
            let connection = Store::open(&database, clock).unwrap();
            gate(&jobs, &slots, &connection, FOREVER).start(
                "check",
                &JobSpec {
                    ticket: id,
                    ..spec(JobKind::Check)
                },
            )
        });
        slots.until(|taken| taken.queued == 1);
        store.pause_as_owner("pause while queued").unwrap();
        slots.free_key("full");
        assert!(matches!(
            task.join().unwrap(),
            Err(PortError::RateLimited {
                held_by: HeldBy::Paused,
                ..
            })
        ));
    });
    assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
    assert_eq!(slots.in_use(), 0);
}

/// A repo paused while its build runs (settings.md, "A pause for one repo"):
/// the build finishes, its check does not launch until the resume.
#[test]
fn a_repo_paused_between_two_jobs_holds_the_second_until_the_resume() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    let (store, _) = store();
    let ticket = ticket(&store, "t", &[]).id;
    store.claim(ticket, HOLDER, LEASE).unwrap();
    let paused = std::cell::Cell::new(false);
    let ask = || paused.get().then(|| "acme/widgets".to_string());
    let gated = Gated {
        paused: &ask,
        ..gate(&jobs, &slots, &store, FOREVER)
    };
    let run = store.start_run(ticket, "lane-host").unwrap();
    let build = store.new_job(run, ticket, JobKind::Build).unwrap();
    let first = JobSpec {
        ticket,
        ..spec(JobKind::Build)
    };
    gated.start(&build.key, &first).expect("the build starts");
    // The pause lands while the build runs; the build is not touched.
    paused.set(true);
    assert_eq!(jobs.running.load(Ordering::SeqCst), 1);
    let check = store.new_job(run, ticket, JobKind::Check).unwrap();
    let second = JobSpec {
        ticket,
        ..spec(JobKind::Check)
    };
    match gated.start(&check.key, &second) {
        Err(PortError::RateLimited { held_by, .. }) => {
            assert_eq!(held_by, HeldBy::RepoPaused("acme/widgets".to_string()));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(jobs.running.load(Ordering::SeqCst), 1, "no check started");
    paused.set(false);
    gated
        .start(&check.key, &second)
        .expect("the resume lets it start");
    assert_eq!(jobs.running.load(Ordering::SeqCst), 2);
}
