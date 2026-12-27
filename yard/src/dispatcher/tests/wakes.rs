//! The tick cadence (pipeline.md, "Tick cadence"): the wake signal brings
//! the next tick forward to `wake_floor_secs`, several wakes make one tick,
//! and with none the ticks stay `tick_secs` apart. `pause` runs on a fake
//! clock the test's sleep advances.

use std::path::PathBuf;
use std::sync::mpsc;

use super::*;
use crate::config::Live;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::fake::FakeJobRunner;
use crate::ports::job_runner::{JobKind, JobRunner, JobSpec};
use crate::service::pass::FreshJobs;
use crate::types::Tier;

/// The first ticket's pass holds the one lane until the test lets its job
/// end; every other pass ends at once. Each pass ends in a wait, so the
/// ticket does not run again within the test.
struct HeldJob {
    held: TicketId,
    end: Mutex<mpsc::Receiver<()>>,
    /// Raised this many times inside each pass, as a pass's job ends do.
    raises: usize,
}

impl Lanes for HeldJob {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        if id == self.held {
            let _ = self.end.lock().unwrap().recv();
        }
        for _ in 0..self.raises {
            shared.wake.raise();
        }
        Ok(Report {
            outcome: Outcome::Wait {
                step: Step::Build,
                on: Wait::ChecksPending,
            },
            alerts: Vec::new(),
        })
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }
}

struct Setup {
    dispatcher: Dispatcher,
    fake: Arc<FakeClock>,
    shared: Arc<Shared>,
    store: Store,
    end: mpsc::Sender<()>,
    held: TicketId,
    _dir: crate::testing::TempDir,
}

/// A dispatcher with one lane, `tick_secs = 30` and `wake_floor_secs = 2`,
/// whose passes are [`HeldJob`]'s, holding `held_name`'s pass.
fn setup(name: &str, held_name: &str, raises: usize) -> Setup {
    let (mut config, dir) = config(name);
    config.service.tick_secs = 30;
    config.service.wake_floor_secs = 2;
    let config = one_build_entry(config, 1);
    let fake = Arc::new(FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let held = ticket(&store, held_name, &[]).id;
    let (end, ended) = mpsc::channel();
    let lanes = HeldJob {
        held,
        end: Mutex::new(ended),
        raises,
    };
    let shared = Arc::new(Shared::new(4));
    let dispatcher = Dispatcher::new(config, clock, Arc::new(lanes), shared.clone()).unwrap();
    Setup {
        dispatcher,
        fake,
        shared,
        store,
        end,
        held,
        _dir: dir,
    }
}

impl Setup {
    /// Run `pause` on the fake clock: returns whether a wake ended it and
    /// how long it waited.
    fn pause(&mut self) -> (bool, Duration) {
        let start = self.fake.monotonic();
        let fake = self.fake.clone();
        let woken = self.dispatcher.pause(|step, _| fake.advance(step));
        (woken, self.fake.monotonic() - start)
    }
}

/// With `tick_secs = 30`, the end of the job that held the one lane wakes
/// the dispatcher: the next tick runs 2 s (the floor) after the last, not
/// 30, and starts the ticket that was waiting for the lane.
#[test]
fn a_job_end_starts_the_next_step_within_the_floor() {
    let mut setup = setup("wake-job-end", "held", 0);
    let waiting = ticket(&setup.store, "waiting", &[]).id;
    let held = setup.held;

    assert_eq!(setup.dispatcher.tick().unwrap(), [held]);
    // Nothing woke it yet: the wait would be the whole tick.
    assert!(!setup.shared.wake.raised());

    // The held job ends; its pass ends and raises the wake.
    setup.end.send(()).unwrap();
    let begun = std::time::Instant::now();
    while !setup.shared.wake.raised() {
        assert!(begun.elapsed() < Duration::from_secs(10), "no wake raised");
        std::thread::sleep(Duration::from_millis(5));
    }
    while setup.shared.lock().running.contains(&held) {
        std::thread::sleep(Duration::from_millis(5));
    }

    let (woken, waited) = setup.pause();
    assert!(woken);
    assert_eq!(waited, Duration::from_secs(2));
    assert_eq!(setup.dispatcher.tick().unwrap(), [waiting]);
    setup.dispatcher.settle();
}

/// Ten wakes raised during one tick make one following tick: the pause
/// after it ends at the floor, and the pause after that waits out the
/// whole `tick_secs`.
#[test]
fn ten_wakes_during_a_tick_make_one_following_tick() {
    let mut setup = setup("wake-ten", "raising", 10);
    let raising = setup.held;
    setup.end.send(()).unwrap();

    assert_eq!(setup.dispatcher.tick().unwrap(), [raising]);
    // The pass, which raised ten times and then ended, is over before the
    // pause begins.
    setup.dispatcher.settle();
    assert!(setup.shared.wake.raised());

    assert_eq!(setup.pause(), (true, Duration::from_secs(2)));
    // The ticket waits now, so this tick starts nothing and raises nothing.
    assert!(setup.dispatcher.tick().unwrap().is_empty());
    assert_eq!(setup.pause(), (false, Duration::from_secs(30)));
}

/// With no wake, the ticks stay `tick_secs` apart.
#[test]
fn with_no_wakes_ticks_stay_tick_secs_apart() {
    let mut setup = setup("wake-none", "idle", 0);
    // Its one ticket's pass holds the lane for the whole test.
    setup.dispatcher.tick().unwrap();
    for _ in 0..3 {
        assert_eq!(setup.pause(), (false, Duration::from_secs(30)));
        assert!(setup.dispatcher.tick().unwrap().is_empty());
    }
    setup.end.send(()).unwrap();
    setup.dispatcher.settle();
}

fn job_spec() -> JobSpec {
    JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket: TicketId(1),
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Build,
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

/// What a pass's runner does to the wake when its job is `held` running or
/// has ended, through `wait_for` or, when `blocking`, `wait`: whether the
/// wait saw the end, and whether the wake is raised after it. The pass is
/// still alive throughout.
fn waits_on_a_job(held: bool, blocking: bool) -> (bool, bool) {
    let (config, _dir) = config("wake-fresh");
    let live = Live::loaded(config, toml::Table::new());
    let wake = Wake::default();
    let fake = FakeJobRunner::new();
    let handle = fake.start("k", &job_spec()).unwrap();
    fake.hold(held);
    let slot = std::cell::RefCell::new(Some(fake));
    let build = |_: &Config| Ok(Box::new(slot.borrow_mut().take().unwrap()) as Box<dyn JobRunner>);
    let fresh = FreshJobs::new(&live, &build, live.get())
        .unwrap()
        .waking(&wake);
    let ended = match blocking {
        true => fresh.wait(&handle).is_ok(),
        false => fresh
            .wait_for(&handle, Duration::from_secs(1))
            .unwrap()
            .is_some(),
    };
    (ended, wake.raised())
}

/// The in-process raiser: a wait that sees a job end raises the wake, a
/// wait_for that times out raises nothing.
#[test]
fn a_wait_that_sees_a_job_end_raises_the_wake() {
    assert_eq!(waits_on_a_job(true, false), (false, false));
    assert_eq!(waits_on_a_job(false, false), (true, true));
    assert_eq!(waits_on_a_job(false, true), (true, true));
}

/// A pass whose in-process job ends while the pass lives on: the end is
/// signalled to the test, which then finds the wake raised, though the pass
/// itself has not returned and nothing else raised it.
struct EndingJob {
    held: TicketId,
    ended: Mutex<mpsc::Sender<()>>,
    end: Mutex<mpsc::Receiver<()>>,
}

impl Lanes for EndingJob {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        if id == self.held {
            let live = Live::loaded(config("wake-ending").0, toml::Table::new());
            let fake = FakeJobRunner::new();
            let handle = fake.start("k", &job_spec()).unwrap();
            let slot = std::cell::RefCell::new(Some(fake));
            let build =
                |_: &Config| Ok(Box::new(slot.borrow_mut().take().unwrap()) as Box<dyn JobRunner>);
            let fresh = FreshJobs::new(&live, &build, live.get())
                .unwrap()
                .waking(&shared.wake);
            fresh.wait(&handle).unwrap();
            self.ended.lock().unwrap().send(()).unwrap();
            let _ = self.end.lock().unwrap().recv();
        }
        Ok(Report {
            outcome: Outcome::Wait {
                step: Step::Build,
                on: Wait::ChecksPending,
            },
            alerts: Vec::new(),
        })
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }
}

/// With `tick_secs = 30` and two lanes, a job that ends in process inside a
/// pass that goes on wakes the dispatcher: the pause ends at the floor and
/// the next tick starts the ticket that waits, with no raise but the job's.
#[test]
fn an_in_process_job_end_wakes_a_paused_dispatcher_while_its_pass_runs() {
    let (mut config, dir) = config("wake-inproc");
    config.service.tick_secs = 30;
    config.service.wake_floor_secs = 2;
    let config = one_build_entry(config, 2);
    let fake = Arc::new(FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let held = ticket(&store, "held", &[]).id;
    let (ended, ended_rx) = mpsc::channel();
    let (end, end_rx) = mpsc::channel();
    let lanes = EndingJob {
        held,
        ended: Mutex::new(ended),
        end: Mutex::new(end_rx),
    };
    let shared = Arc::new(Shared::new(4));
    let mut dispatcher = Dispatcher::new(config, clock, Arc::new(lanes), shared.clone()).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), [held]);
    // Filed after the tick: only a following tick can start it.
    let waiting = ticket(&store, "waiting", &[]).id;
    ended_rx.recv().unwrap();
    assert!(shared.wake.raised());
    assert!(shared.lock().running.contains(&held), "the pass still runs");

    let start = fake.monotonic();
    let stepper = fake.clone();
    let woken = dispatcher.pause(|step, _| stepper.advance(step));
    assert!(woken);
    assert_eq!(fake.monotonic() - start, Duration::from_secs(2));
    assert_eq!(dispatcher.tick().unwrap(), [waiting]);
    end.send(()).unwrap();
    drop(dir);
    dispatcher.settle();
}

/// A wake raised during a pause, as a command from another thread does,
/// ends it at the floor and the tick after it runs. The pause waits as
/// `run` does (`wait_step`): the raise comes only once a thread is blocked
/// in the wake's wait, so it is that wait the raise ends.
#[test]
fn a_wake_raised_during_the_pause_ends_it_and_the_next_tick_runs() {
    let mut setup = setup("wake-during", "held", 0);
    let waiting = ticket(&setup.store, "waiting", &[]).id;
    let held = setup.held;
    assert_eq!(setup.dispatcher.tick().unwrap(), [held]);
    assert!(!setup.shared.wake.raised());

    let shared = setup.shared.clone();
    let raiser = std::thread::spawn(move || {
        while shared.wake.waiters() == 0 {
            std::thread::yield_now();
        }
        shared.wake.raise();
    });
    let fake = setup.fake.clone();
    let shared = setup.shared.clone();
    let start = fake.monotonic();
    let mut wait = wait_step(&shared);
    let woken = setup.dispatcher.pause(|step, early| {
        // The real wait for the steps that may end early; the clock is the
        // test's, so the floor's remainder costs no time.
        if early {
            wait(step, true);
        }
        fake.advance(step);
    });
    raiser.join().unwrap();
    assert!(woken);
    assert_eq!(fake.monotonic() - start, Duration::from_secs(2));
    // The held job's lane is the only one; free it so the next tick can
    // start the ticket that waits.
    setup.end.send(()).unwrap();
    setup.dispatcher.settle();
    assert_eq!(setup.dispatcher.tick().unwrap(), [waiting]);
    setup.dispatcher.settle();
}

/// A job runner whose job ends when the test says: `wait` blocks on the
/// gate, then answers as the fake job does.
struct Gated {
    fake: FakeJobRunner,
    gate: Arc<(Mutex<bool>, std::sync::Condvar)>,
}

impl JobRunner for Gated {
    fn start(
        &self,
        key: &str,
        spec: &JobSpec,
    ) -> Result<crate::ports::job_runner::JobHandle, PortError> {
        self.fake.start(key, spec)
    }
    fn find(&self, key: &str) -> Result<Option<crate::ports::job_runner::JobHandle>, PortError> {
        self.fake.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.fake.stop(key)
    }
    fn wait(
        &self,
        job: &crate::ports::job_runner::JobHandle,
    ) -> Result<crate::ports::job_runner::JobState, PortError> {
        let (open, changed) = &*self.gate;
        let mut open = open.lock().unwrap();
        while !*open {
            open = changed.wait(open).unwrap();
        }
        self.fake.wait(job)
    }
    fn result(
        &self,
        job: &crate::ports::job_runner::JobHandle,
    ) -> Result<crate::ports::job_runner::JobResult, PortError> {
        self.fake.result(job)
    }
}

/// A ticket whose first pass starts a job through the pass's runner and
/// waits for it; its later passes are its next steps, recorded.
struct Chained {
    gate: Arc<(Mutex<bool>, std::sync::Condvar)>,
    passes: Mutex<Vec<TicketId>>,
}

impl Lanes for Chained {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        let first = {
            let mut passes = self.passes.lock().unwrap();
            passes.push(id);
            passes.len() == 1
        };
        if first {
            let live = Live::loaded(config("wake-chained").0, toml::Table::new());
            let gate = self.gate.clone();
            let build = move |_: &Config| {
                Ok(Box::new(Gated {
                    fake: FakeJobRunner::new(),
                    gate: gate.clone(),
                }) as Box<dyn JobRunner>)
            };
            let fresh = FreshJobs::new(&live, &build, live.get())
                .unwrap()
                .waking(&shared.wake);
            let handle = fresh.start("k", &job_spec()).unwrap();
            fresh.wait(&handle).unwrap();
        }
        Ok(Report {
            outcome: Outcome::Wait {
                step: Step::Build,
                on: Wait::ChecksPending,
            },
            alerts: Vec::new(),
        })
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }
}

/// D-1101-2: with `tick_secs = 30`, a real job of a ticket ends through the
/// job runner port while the dispatcher waits on the real wake wait (a fake
/// clock only counts the 30 s); the same ticket's next step starts at the
/// floor, and well within 5 s of wall time.
#[test]
fn a_job_ending_through_the_runner_starts_the_same_tickets_next_step_within_the_floor() {
    let (mut config, _dir) = config("wake-chain");
    config.service.tick_secs = 30;
    config.service.wake_floor_secs = 2;
    // The pass returns once its job has ended and the ticket's next pass is
    // due at once, so only the dispatcher's sleep can delay it.
    config.service.wait_secs = 0;
    let config = one_build_entry(config, 1);
    let fake = Arc::new(FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "chained", &[]).id;
    let gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let lanes = Arc::new(Chained {
        gate: gate.clone(),
        passes: Mutex::new(Vec::new()),
    });
    let shared = Arc::new(Shared::new(4));
    let mut dispatcher = Dispatcher::new(config, clock, lanes.clone(), shared.clone()).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), [id]);
    assert!(!shared.wake.raised());

    // The job ends only once the dispatcher is blocked in the wake wait.
    let ender = {
        let shared = shared.clone();
        std::thread::spawn(move || {
            while shared.wake.waiters() == 0 {
                std::thread::yield_now();
            }
            let (open, changed) = &*gate;
            *open.lock().unwrap() = true;
            changed.notify_all();
        })
    };
    let wall = std::time::Instant::now();
    let start = fake.monotonic();
    let mut wait = wait_step(&shared);
    let stepper = fake.clone();
    let woken = dispatcher.pause(|step, early| {
        if early {
            wait(step, true);
        }
        stepper.advance(step);
    });
    ender.join().unwrap();
    assert!(woken, "the job's end did not wake the dispatcher");
    assert_eq!(fake.monotonic() - start, Duration::from_secs(2));
    assert!(wall.elapsed() < Duration::from_secs(5));

    // The pass that waited on the job returns, freeing the lane.
    while shared.lock().running.contains(&id) {
        std::thread::yield_now();
    }
    assert_eq!(dispatcher.tick().unwrap(), [id]);
    dispatcher.settle();
    assert_eq!(*lanes.passes.lock().unwrap(), [id, id]);
}
