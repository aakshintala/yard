//! `yard status` on a tick that runs long or has stopped (pipeline.md,
//! "Tick cadence"; D-1694-1, D-2603-2): the long tick asked from inside a slow step, on a fake clock that step
//! advances.

use serde_json::{Value, json};

use super::*;
use crate::ports::clock::fake::FakeClock;

type Status = (Value, String);

/// Reading main's CI takes 5 minutes, once a tick: it asks for the status a
/// second before they are up and as they are.
struct SlowMain {
    config: Config,
    fake: Arc<FakeClock>,
    shared: Arc<Shared>,
    seen: Arc<Mutex<Vec<Status>>>,
    /// Panic once both are asked.
    panics: bool,
}

fn status(config: &Config, fake: &Arc<FakeClock>, shared: &Shared) -> Status {
    let clock: Arc<dyn Clock> = fake.clone();
    crate::service::server::status(config, &clock, shared).unwrap()
}

impl SlowMain {
    fn observe(&self) {
        let mut seen = self.seen.lock().unwrap();
        if !seen.is_empty() {
            return;
        }
        for secs in [LONG_TICK_MINUTES * 60 - 1, 1] {
            self.fake.advance(Duration::from_secs(secs));
            seen.push(status(&self.config, &self.fake, &self.shared));
        }
        drop(seen);
        assert!(!self.panics, "a step that panics");
    }
}

impl Lanes for SlowMain {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket in this test")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        if self.panics {
            return Ok(BaseCi::Red);
        }
        self.observe();
        Ok(BaseCi::Green)
    }

    fn main_run(
        &self,
        _: &str,
        _: &[String],
        _: &crate::dispatcher::Filed<'_>,
    ) -> Result<Option<MainRun>, ConductorError> {
        self.observe();
        Ok(None)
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
    config: Config,
    fake: Arc<FakeClock>,
    shared: Arc<Shared>,
    seen: Arc<Mutex<Vec<Status>>>,
    _dir: TempDir,
}

fn rig(name: &str, panics: bool) -> Rig {
    let (config, dir) = config(name);
    let fake = Arc::new(FakeClock::new(Timestamp(1_000)));
    let shared = Arc::new(Shared::new(1));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let lanes = SlowMain {
        config: config.clone(),
        fake: fake.clone(),
        shared: shared.clone(),
        seen: seen.clone(),
        panics,
    };
    let clock: Arc<dyn Clock> = fake.clone();
    let mut dispatcher =
        Dispatcher::new(config.clone(), clock, Arc::new(lanes), shared.clone()).unwrap();
    dispatcher.backup_write = Some(Arc::new(|_: &backup::Copier, _: Timestamp| {
        Err(DispatchError::Backup {
            path: PathBuf::from("backups"),
            source: std::io::Error::other("no space left"),
        })
    }));
    Rig {
        dispatcher,
        config,
        fake,
        shared,
        seen,
        _dir: dir,
    }
}

impl Rig {
    /// The slow step saw no line a second short of 5 minutes, and at 5 one
    /// that names it.
    fn assert_seen(&self) {
        let seen = std::mem::take(&mut *self.seen.lock().unwrap());
        let [(before, before_text), (at, at_text)] = &seen[..] else {
            panic!("asked {} times", seen.len());
        };
        assert_eq!(before["long_tick"], Value::Null);
        assert!(!before_text.contains("dispatcher:"), "{before_text}");
        assert_eq!(
            at["long_tick"],
            json!({"running_secs": 300, "step": "reading main's CI"})
        );
        let line = "\ndispatcher: this tick has run 5m, now reading main's CI\n";
        assert!(at_text.contains(line), "{at_text}");
        assert!(!at_text.contains("stopped"), "{at_text}");
    }

    /// The tick is over: no line, until none has finished for too long, and
    /// then no long tick either.
    fn assert_ended(&self) {
        let (value, text) = status(&self.config, &self.fake, &self.shared);
        assert_eq!(value["long_tick"], Value::Null);
        assert!(!text.contains("dispatcher:"), "{text}");
        self.fake.advance(Duration::from_secs(3_600));
        let (value, text) = status(&self.config, &self.fake, &self.shared);
        assert_eq!(value["long_tick"], Value::Null);
        assert!(text.contains("\ndispatcher: stopped: "), "{text}");
    }

    fn text(&self) -> String {
        status(&self.config, &self.fake, &self.shared).1
    }
}

#[test]
fn status_names_the_step_of_a_tick_at_5_minutes_until_the_tick_ends() {
    let mut rig = rig("long-tick", false);
    rig.dispatcher.tick().unwrap();
    rig.assert_seen();
    rig.assert_ended();

    // The next tick takes the failed backup and ends in its error.
    let limit = std::time::Instant::now() + Duration::from_secs(30);
    while !rig.dispatcher.backup.as_ref().unwrap().handle.is_finished() {
        assert!(std::time::Instant::now() < limit, "the backup never ended");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Its 5 minutes count from its own start, not the first tick's. A
    // first read is still waited for, unlike later refreshes.
    rig.dispatcher.force_first_main_reads();
    assert!(rig.dispatcher.tick().is_err());
    rig.assert_seen();
    rig.assert_ended();
}

#[test]
fn status_warns_when_no_tick_has_finished_for_five_minutes() {
    let mut rig = rig("stopped-dispatcher", false);
    rig.dispatcher.tick().unwrap();
    rig.fake.advance(Duration::from_secs(300));
    let (_, text) = status(&rig.config, &rig.fake, &rig.shared);
    assert!(
        text.contains("dispatcher:") && text.contains("stopped"),
        "{text}"
    );
}

#[test]
fn the_stopped_line_counts_from_the_start_is_left_out_while_paused_and_goes_after_a_tick() {
    let mut rig = rig("stopped-since-start", false);
    let started = crate::store::shown_at(rig.fake.now());
    let line = format!("\ndispatcher: stopped: no tick has finished since {started}\n");
    rig.fake.advance(Duration::from_secs(299));
    assert!(!rig.text().contains("dispatcher:"), "{}", rig.text());
    rig.fake.advance(Duration::from_secs(1));
    assert!(rig.text().contains(&line), "{}", rig.text());
    rig.shared.lock().paused = true;
    assert!(!rig.text().contains("dispatcher:"), "{}", rig.text());
    rig.shared.lock().paused = false;
    // Twice `tick_secs`, when that is longer than 5 minutes.
    rig.config.service.tick_secs = 200;
    assert!(!rig.text().contains("dispatcher:"), "{}", rig.text());
    rig.fake.advance(Duration::from_secs(100));
    assert!(rig.text().contains(&line), "{}", rig.text());
    // The rig's step takes 5 minutes itself, and the tick's end clears it.
    rig.dispatcher.tick().unwrap();
    assert!(!rig.text().contains("dispatcher:"), "{}", rig.text());
}

#[test]
fn the_line_goes_when_the_tick_panics() {
    let mut rig = rig("long-tick-panic", true);
    let ended = std::panic::catch_unwind(AssertUnwindSafe(|| rig.dispatcher.tick()));
    assert!(ended.is_err());
    rig.assert_seen();
    rig.assert_ended();
}
