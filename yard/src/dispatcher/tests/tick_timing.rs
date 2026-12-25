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
