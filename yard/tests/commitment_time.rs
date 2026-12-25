//! Time triggers fire on the dispatcher's tick, each once, by the fake clock.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::sync::Arc;
use std::time::Duration;

use yard::conductor::{ConductorError, Report};
use yard::config::Config;
use yard::dispatcher::Dispatcher;
use yard::ports::clock::fake::FakeClock;
use yard::ports::github::BaseCi;
use yard::service::{Lanes, Shared};
use yard::store::{CommitmentState, PostFilter, PostKind, Store, shown_at};
use yard::types::{TicketId, Timestamp};

/// No ticket exists, so no pass runs.
struct NoPasses;

impl Lanes for NoPasses {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to run")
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
    ) -> Result<Vec<yard::store::EventRow>, ConductorError> {
        unreachable!("no ticket to adopt")
    }
}

#[test]
fn a_time_trigger_fires_once_on_the_first_tick_at_or_after_its_time() {
    let dir = hermetic::temp_path("ctime");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.toml");
    // A single-host config: the example is the box's, with a worker.
    let text = include_str!("../yard.example.toml")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "");
    std::fs::write(&path, text).unwrap();
    let config = Config::load(&path).unwrap();
    // 2026-12-03T00:00Z.
    let clock = Arc::new(FakeClock::new(Timestamp(1_796_256_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let mut dispatcher = Dispatcher::new(
        config,
        clock.clone(),
        Arc::new(NoPasses),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    let added = store
        .add_commitment("surveyor", "in:2h", "check the build", 30)
        .unwrap();
    assert_eq!(added.trigger, "at:2026-12-03T02:00Z");
    let due = || {
        store
            .read_posts(&PostFilter {
                addressee: "surveyor",
                after: 0,
                kind: Some(PostKind::Due),
                open_questions: false,
            })
            .unwrap()
    };

    dispatcher.tick().unwrap();
    clock.advance(Duration::from_secs(2 * 3600 - 1));
    dispatcher.tick().unwrap();
    assert!(due().is_empty());

    clock.advance(Duration::from_secs(1));
    dispatcher.tick().unwrap();
    clock.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    let posts = due();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].sender, "yardd");
    // 2026-12-03T02:00Z, in this host's zone.
    let fired = shown_at(Timestamp(1_796_263_200_000));
    assert_eq!(
        posts[0].body,
        format!(
            "surveyor has owed a reply here for 2 hours\n\nC-{}: check the build\ntrigger: at:{fired}\ntime: {fired}",
            added.id
        )
    );
    assert_eq!(
        store.commitment(added.id).unwrap().state,
        CommitmentState::Fired
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An `every:1h` commitment fires on the tick of each hour, three times in
/// three hours; `yardd` down across a fire time fires it once on its first
/// tick after the restart, and not again.
#[test]
fn an_every_commitment_fires_each_hour_and_once_after_a_restart_across_a_tick() {
    let dir = hermetic::temp_path("cevery");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.toml");
    std::fs::write(&path, include_str!("../yard.example.toml")).unwrap();
    // 2026-12-03T00:00Z.
    let clock = Arc::new(FakeClock::new(Timestamp(1_796_256_000_000)));
    let start = |clock: &Arc<FakeClock>| {
        let config = Config::load(&path).unwrap();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let dispatcher = Dispatcher::new(
            config,
            clock.clone(),
            Arc::new(NoPasses),
            Arc::new(Shared::new(1)),
        )
        .unwrap();
        (store, dispatcher)
    };
    let (store, mut dispatcher) = start(&clock);
    let added = store
        .add_repeating_commitment("surveyor", "every:1h", "look at the queue", 30, Some(1))
        .unwrap();
    let fires = |store: &Store| {
        store
            .read_posts(&PostFilter {
                addressee: "surveyor",
                after: 0,
                kind: Some(PostKind::Due),
                open_questions: false,
            })
            .unwrap()
            .len()
    };
    // A tick each 10 minutes for three hours.
    for _ in 0..18 {
        clock.advance(Duration::from_secs(600));
        dispatcher.tick().unwrap();
    }
    assert_eq!(fires(&store), 3);

    // yardd stops 10 minutes before the fourth hour and starts 30 minutes
    // after it.
    clock.advance(Duration::from_secs(50 * 60));
    dispatcher.tick().unwrap();
    drop((store, dispatcher));
    clock.advance(Duration::from_secs(40 * 60));
    let (store, mut dispatcher) = start(&clock);
    assert_eq!(fires(&store), 3);
    dispatcher.tick().unwrap();
    assert_eq!(fires(&store), 4);
    clock.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    assert_eq!(fires(&store), 4);
    let now = store.commitment(added.id).unwrap();
    assert_eq!((now.state, now.fires), (CommitmentState::Open, 4));
    let _ = std::fs::remove_dir_all(&dir);
}
