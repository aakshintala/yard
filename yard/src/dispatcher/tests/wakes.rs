//! The tick cadence (pipeline.md, "Tick cadence"): the wake signal brings
//! the next tick forward to `wake_floor_secs`, several wakes make one tick,
//! and with none the ticks stay `tick_secs` apart. `pause` runs on a fake
//! clock the test's sleep advances.

use std::sync::mpsc;

use super::*;
use crate::ports::clock::fake::FakeClock;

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
