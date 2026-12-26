//! The line a tick over 1 s logs when it ends (pipeline.md, "Tick cadence"),
//! on a fake clock that the slow step moves on. The processor time in the
//! line is the real thread's, so these tests check only the wall figures.

use super::*;
use crate::ports::clock::fake::FakeClock;

type Lines = Arc<Mutex<Vec<String>>>;

/// Reading main's CI takes 2 seconds, once a tick, and panics when `panics`.
struct SlowMain {
    fake: Arc<FakeClock>,
    panics: bool,
}

impl Lanes for SlowMain {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket in this test")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        self.fake.advance(Duration::from_secs(2));
        assert!(!self.panics, "a step that panics");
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

struct Rig {
    dispatcher: Dispatcher,
    lines: Lines,
    _dir: TempDir,
}

/// A rig whose first backup fails, so the second tick ends in its error.
fn rig(name: &str, panics: bool) -> Rig {
    let (config, dir) = config(name);
    let fake = Arc::new(FakeClock::new(Timestamp(1_000)));
    let shared = Arc::new(Shared::new(1));
    let lines: Lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    shared
        .tick
        .log_to(move |line| sink.lock().unwrap().push(line.to_string()));
    let lanes = SlowMain {
        fake: fake.clone(),
        panics,
    };
    let clock: Arc<dyn Clock> = fake;
    let mut dispatcher = Dispatcher::new(config, clock, Arc::new(lanes), shared).unwrap();
    dispatcher.backup_write = Some(Arc::new(|_: &backup::Copier, _: Timestamp| {
        Err(DispatchError::Backup {
            path: PathBuf::from("backups"),
            source: std::io::Error::other("no space left"),
        })
    }));
    Rig {
        dispatcher,
        lines,
        _dir: dir,
    }
}

impl Rig {
    /// The lines logged so far, taken.
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.lines.lock().unwrap())
    }
}

#[test]
fn a_tick_over_a_second_logs_the_step_that_took_the_time() {
    let mut rig = rig("tick-timing-slow", false);
    rig.dispatcher.tick().unwrap();
    let lines = rig.take();
    let [line] = &lines[..] else {
        panic!("{lines:?}")
    };
    assert!(
        line.starts_with("tick took 2.00 s (cpu ")
            && line.contains("): reading main's CI 2.00 s (cpu "),
        "{line}"
    );
}

#[test]
fn a_tick_that_ends_in_an_error_logs_its_line() {
    let mut rig = rig("tick-timing-error", false);
    rig.dispatcher.tick().unwrap();
    rig.take();
    // The first tick started the backup, which fails on its own thread.
    let limit = std::time::Instant::now() + Duration::from_secs(30);
    while !rig.dispatcher.backup.as_ref().unwrap().handle.is_finished() {
        assert!(std::time::Instant::now() < limit, "the backup never ended");
        std::thread::sleep(Duration::from_millis(5));
    }
    // A minute later main is read again; the failed backup still ends the tick.
    rig.dispatcher.clock.sleep(Duration::from_secs(60));
    assert!(rig.dispatcher.tick().is_err());
    let lines = rig.take();
    assert!(
        lines.len() == 1 && lines[0].starts_with("tick took 2.00 s (cpu "),
        "{lines:?}"
    );
}

#[test]
fn a_tick_that_panics_logs_its_line() {
    let mut rig = rig("tick-timing-panic", true);
    let ended = std::panic::catch_unwind(AssertUnwindSafe(|| rig.dispatcher.tick()));
    assert!(ended.is_err());
    let lines = rig.take();
    assert!(
        lines.len() == 1 && lines[0].starts_with("tick took 2.00 s (cpu "),
        "{lines:?}"
    );
}

/// Removing an ended slot helper's worktree takes 2 seconds; no ticket
/// activates, so only the sweep is slow.
struct SlowSweep(Arc<FakeClock>);

impl Lanes for SlowSweep {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no pass in this test")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn remove_scratch_checkout(&self, _: &str, _: &str, _: TicketId) -> Result<(), PortError> {
        self.0.advance(Duration::from_secs(2));
        Ok(())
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

#[test]
fn a_slow_sweep_of_slot_helpers_logs_its_own_step() {
    let (mut config, _dir) = config("tick-timing-sweep");
    config.roles = None;
    let fake = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let (store, _) = crate::store::testing::as_running_activation(
        Store::open(&config.database, clock.clone()).unwrap(),
        "coordinator",
    );
    let helper = store.new_helper("model-a").unwrap();
    store
        .place_helper(helper.id, "example/widgets", "build-host")
        .unwrap();
    store
        .finish_helper(
            helper.id,
            crate::ports::job_runner::JobState::Succeeded,
            "",
            (None, &Default::default()),
            None,
        )
        .unwrap();
    let shared = Arc::new(Shared::new(1));
    let lines: Lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    shared
        .tick
        .log_to(move |line| sink.lock().unwrap().push(line.to_string()));
    let mut dispatcher = Dispatcher::new(config, clock, Arc::new(SlowSweep(fake)), shared).unwrap();
    dispatcher.tick().unwrap();
    let lines = std::mem::take(&mut *lines.lock().unwrap());
    let [line] = &lines[..] else {
        panic!("{lines:?}")
    };
    assert!(
        line.contains("): sweeping slot helpers 2.00 s (cpu "),
        "{line}"
    );
}
