//! `[limits]` are read once, when a job starts (settings.md, D-265-1): a
//! `yard set` while a pass runs is taken by the next pass, not by it.

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::store::ADMIN;

/// Each pass ends in an error. The first, while it runs, has admin lower
/// `limits.pass_errors` to 1, as `yard set` from another process does.
struct LowersWhileRunning {
    file: Config,
    clock: Arc<dyn Clock>,
    passes: Mutex<u32>,
}

impl Lanes for LowersWhileRunning {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        let mut passes = self.passes.lock().unwrap();
        *passes += 1;
        if *passes == 1 {
            let store = Store::open(&self.file.database, self.clock.clone()).unwrap();
            crate::settings::set(
                &self.file,
                &store,
                "limits.pass_errors",
                Some("1"),
                ADMIN,
                "park sooner",
            )
            .unwrap();
        }
        Failing.pass(TicketId(0), &Shared::new(1))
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

/// D-265-1: `limits.pass_errors` lowered from 3 to 1 while a pass runs.
/// That pass parks by the 3 it began with, so its error does not park; the
/// next pass begins with 1 and its error parks, naming the 1.
#[test]
fn a_running_pass_keeps_the_limits_it_began_with_and_the_next_takes_the_new() {
    let (file, _dir) = config("limits-at-start");
    assert_eq!(file.limits.pass_errors, 3);
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&file.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let lanes = LowersWhileRunning {
        file: file.clone(),
        clock: clock.clone(),
        passes: Mutex::new(0),
    };
    let shared = Shared::new(1);
    // Each pass takes the config in force as it starts, as the tick hands
    // it to `Dispatcher::start`.
    let at_start = || crate::settings::in_force(&file, &store).unwrap();

    let first = at_start();
    shared.lock().running.insert(id);
    assert!(pass(&lanes, &shared, &clock, &first, id).is_err());
    assert_eq!(
        at_start().limits.pass_errors,
        1,
        "the set value is in force"
    );
    assert_eq!(first.limits.pass_errors, 3, "the running pass kept its own");
    assert!(
        store
            .events(id)
            .unwrap()
            .iter()
            .all(|event| event.name != "parked"),
        "one error under the 3 the pass began with parks nothing"
    );

    let second = at_start();
    shared.lock().running.insert(id);
    assert!(pass(&lanes, &shared, &clock, &second, id).is_err());
    let park = store.events(id).unwrap().pop().unwrap();
    assert_eq!(park.name, "parked");
    assert_eq!(park.payload["reason"], "pass_failed");
    let seen = park.payload["seen"].as_str().unwrap();
    assert!(seen.starts_with("1 passes in a row"), "{seen}");
}
