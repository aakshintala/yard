//! A slot wake advances only a build-slot retry, including a wake racing
//! with the end of its pass. Other retries must not hammer a rate limit.

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::service::gate::Need;

struct Checks;

impl Lanes for Checks {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        let slots = shared.slots("lane-host");
        let outcome = match slots.take(
            "older",
            Duration::ZERO,
            &Need {
                ticket: Some(id),
                retry_secs: 60,
                ..Need::default()
            },
        ) {
            Ok(_) => Outcome::Wait {
                step: Step::Build,
                on: Wait::ChecksPending,
            },
            Err(_) => Outcome::Wait {
                step: Step::Build,
                on: Wait::BuildSlot("lane-host".into()),
            },
        };
        Ok(Report {
            outcome,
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
        unreachable!()
    }
}

#[test]
fn an_absent_checks_ticket_runs_on_the_woken_tick_not_at_its_retry_time() {
    let (config, _dir) = config("slot-wake-tick");
    let mut config = one_build_entry(config, 1);
    config.service.wait_secs = 60;
    let fake = Arc::new(FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "older", &[]).id;
    let shared = Arc::new(Shared::new(1));
    let slots = shared.slots("lane-host");
    slots.set_clock(clock.clone());
    slots.reserve("running", None);
    let mut dispatcher = Dispatcher::new(config, clock, Arc::new(Checks), shared.clone()).unwrap();
    assert_eq!(dispatcher.tick().unwrap(), [id]);
    dispatcher.settle();
    assert_eq!(
        shared.lock().not_before.get(&id),
        Some(&Duration::from_secs(60))
    );
    fake.advance(Duration::from_secs(1));
    slots.free_key("running");
    assert_eq!(
        slots.take(
            "later",
            Duration::ZERO,
            &Need {
                ticket: Some(TicketId(999)),
                retry_secs: 60,
                ..Need::default()
            }
        ),
        Err(crate::service::gate::HeldBack::Queued { ticket: Some(id) })
    );
    assert!(shared.wake.raised());
    assert_eq!(dispatcher.tick().unwrap(), [id]);
    dispatcher.settle();
    assert_eq!(slots.number("older"), Some(1));
    assert_eq!(fake.monotonic(), Duration::from_secs(1));
}

struct Retrying {
    on: Option<Wait>,
    during: bool,
}

impl Lanes for Retrying {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        if self.during {
            shared.wake.slot(id);
            // A tick observing a running pass must not consume its request.
            shared.wake.retry_slots(&mut shared.lock());
        }
        let Some(on) = self.on.clone() else {
            return Err(ConductorError::Panicked("test error".into()));
        };
        Ok(Report {
            outcome: Outcome::Wait {
                step: Step::Build,
                on,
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
        unreachable!()
    }
}

#[test]
fn only_build_slot_retries_are_brought_forward_even_when_the_wake_races_a_pass() {
    let (config, _dir) = config("slot-wake-retries");
    let fake = Arc::new(FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake;
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "waiting", &[]).id;
    let shared = Shared::new(1);
    for during in [false, true] {
        for (on, expected) in [
            (Some(Wait::BuildSlot("lane-host".into())), None),
            (
                Some(Wait::Held(
                    Duration::from_secs(60),
                    crate::ports::HeldBy::BuildSlot {
                        cause: "full",
                        detail: "test host full".into(),
                    },
                )),
                None,
            ),
            (
                Some(Wait::HostCheck {
                    check: "check".into(),
                    host: "lane-host".into(),
                    detail: "waiting for a slot".into(),
                }),
                None,
            ),
            (
                Some(Wait::RateLimited(Duration::from_secs(120))),
                Some(Duration::from_secs(120)),
            ),
            (
                Some(Wait::ChecksPending),
                Some(Duration::from_secs(config.service.wait_secs)),
            ),
            (None, Some(Duration::from_secs(config.service.wait_secs))),
        ] {
            // Put the eligible outcome first: subsequent non-slot outcomes
            // must clear that eligibility, not inherit the previous pass's.
            shared.lock().running.insert(id);
            let lanes = Retrying { on, during };
            let _ = pass(&lanes, &shared, &clock, &config, id);
            if !during {
                shared.wake.slot(id);
                shared.wake.retry_slots(&mut shared.lock());
            }
            assert_eq!(shared.lock().not_before.get(&id).copied(), expected);
        }
    }
}
