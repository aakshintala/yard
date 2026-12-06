//! Time triggers fire on the dispatcher's tick, each once, by the fake clock.

use std::sync::Arc;
use std::time::Duration;

use yard::conductor::{ConductorError, Report};
use yard::config::Config;
use yard::dispatcher::Dispatcher;
use yard::ports::clock::fake::FakeClock;
use yard::ports::github::BaseCi;
use yard::service::{Lanes, Shared};
use yard::store::{CommitmentState, PostFilter, PostKind, Store};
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
    ) -> Result<Vec<yard::store::EventRow>, ConductorError> {
        unreachable!("no ticket to adopt")
    }
}

#[test]
fn a_time_trigger_fires_once_on_the_first_tick_at_or_after_its_time() {
    let dir = std::env::temp_dir().join(format!("yard-ctime-{}", std::process::id()));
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
    assert_eq!(
        posts[0].body,
        format!(
            "C-{}: check the build\ntrigger: at:2026-12-03T02:00Z\ntime: 2026-12-03T02:00Z",
            added.id
        )
    );
    assert_eq!(
        store.commitment(added.id).unwrap().state,
        CommitmentState::Fired
    );
    let _ = std::fs::remove_dir_all(&dir);
}
