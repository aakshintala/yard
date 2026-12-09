//! Clearing idle worktrees' build output (repos.md sections 3 and 5).

use serde_json::json;

use super::*;
use crate::gauges::{DiskGauge, Gauges};
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::{JobKind, JobState};

/// Notes each ticket whose build output it clears, and frees `bytes` each.
struct Clearing {
    bytes: u64,
    cleared: Mutex<Vec<TicketId>>,
}

impl Lanes for Clearing {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no pass in this test")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }

    fn clear_build(&self, ticket: TicketId) -> Result<u64, ConductorError> {
        self.cleared.lock().unwrap().push(ticket);
        Ok(self.bytes)
    }
}

struct Rig {
    dispatcher: Dispatcher,
    store: Store,
    clock: Arc<FakeClock>,
    shared: Arc<Shared>,
    lanes: Arc<Clearing>,
    _dir: TempDir,
}

const HOUR: u64 = 60 * 60;

fn rig(name: &str, bytes: u64) -> Rig {
    let (config, dir) = config(name);
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let lanes = Arc::new(Clearing {
        bytes,
        cleared: Mutex::new(Vec::new()),
    });
    let shared = Arc::new(Shared::new(1));
    let dispatcher = Dispatcher::new(config, clock.clone(), lanes.clone(), shared.clone()).unwrap();
    Rig {
        dispatcher,
        store,
        clock,
        shared,
        lanes,
        _dir: dir,
    }
}

impl Rig {
    fn advance(&self, secs: u64) {
        self.clock.advance(Duration::from_secs(secs));
    }

    fn clear(&self) -> Vec<TicketId> {
        self.dispatcher.clear_builds(self.clock.now());
        std::mem::take(&mut *self.lanes.cleared.lock().unwrap())
    }

    /// A ticket with a worktree on lane-host and one job that ended now.
    fn worktree(&self, title: &str) -> TicketId {
        let id = ticket(&self.store, title, &[]).id;
        self.event(id, "claim.done", json!({}));
        self.event(id, "placed", json!({ "host": "lane-host" }));
        let run = self.store.start_run(id, "lane-host").unwrap();
        let job = self.store.new_job(run, id, JobKind::Build).unwrap();
        self.store
            .finish_job(job.id, JobState::Succeeded, "", None)
            .unwrap();
        id
    }

    fn event(&self, id: TicketId, name: &str, payload: serde_json::Value) {
        self.store.append_event(id, name, &payload).unwrap();
    }

    fn park(&self, id: TicketId) {
        self.event(id, "parked", json!({ "reason": "needs_owner" }));
    }

    fn disk(&self, free_gb: u64) {
        self.shared.slots("lane-host").set_gauges(Some(Gauges {
            disks: vec![DiskGauge {
                path: "/lanes".to_string(),
                free_gb,
                min_free_gb: 20,
                lanes: true,
                unreadable: false,
            }],
            memory: None,
            mem_pressure: None,
            min_avail_mem_pct: 0,
            max_mem_pressure: None,
            clear_below_gb: 30,
        }));
    }

    fn free_gb(&self) -> u64 {
        self.shared.slots("lane-host").gauges().unwrap().disks[0].free_gb
    }
}

/// A park keeps its build for a day, then loses it once; a closing ticket
/// loses it at once; a waiting one keeps it while the disk has room.
#[test]
fn a_park_clears_after_a_day_and_a_close_at_once() {
    let rig = rig("builds-timed", 0);
    let parked = rig.worktree("parked");
    rig.worktree("waiting");
    let closing = rig.worktree("closing");
    rig.park(parked);
    rig.event(closing, "close.requested", json!({}));
    assert_eq!(rig.clear(), vec![closing]);
    rig.advance(23 * HOUR);
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
    rig.advance(HOUR);
    assert_eq!(rig.clear(), vec![parked]);
    rig.advance(HOUR);
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
    let reasons: Vec<String> = rig
        .store
        .events(parked)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == crate::store::BUILD_CLEARED)
        .map(|event| event.payload["why"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(reasons, ["parked a day"]);
}

/// An unpark within the day keeps the build; a stop counts as a park.
#[test]
fn an_unpark_within_the_day_keeps_the_build() {
    let rig = rig("builds-unpark", 0);
    let unparked = rig.worktree("unparked");
    let stopped = rig.worktree("stopped");
    rig.park(unparked);
    rig.event(stopped, SPEND_STOPPED, json!({}));
    rig.advance(12 * HOUR);
    rig.event(unparked, "unparked", json!({}));
    rig.advance(12 * HOUR);
    assert_eq!(rig.clear(), vec![stopped]);
}

/// A worktree with a job running, or a pass at work, is not idle.
#[test]
fn a_ticket_at_work_keeps_its_build() {
    let rig = rig("builds-busy", 0);
    let running = rig.worktree("running job");
    let passing = rig.worktree("pass at work");
    rig.park(running);
    rig.park(passing);
    let run = rig.store.start_run(running, "lane-host").unwrap();
    rig.store.new_job(run, running, JobKind::Build).unwrap();
    rig.shared.lock().running.insert(passing);
    rig.advance(25 * HOUR);
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
}

/// Under `clear_below_gb`, parked goes before an older waiting one, oldest
/// first within a class, and clearing stops once the disk is back above.
#[test]
fn a_low_disk_clears_parked_before_waiting_until_back_above() {
    let rig = rig("builds-low", 15_000_000_000);
    let waiting = rig.worktree("old waiting");
    rig.advance(HOUR);
    let older = rig.worktree("older parked");
    rig.advance(HOUR);
    let newer = rig.worktree("newer parked");
    rig.park(newer);
    rig.park(older);
    rig.disk(35);
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
    rig.disk(10);
    assert_eq!(rig.clear(), vec![older, newer]);
    assert_eq!(rig.free_gb(), 40);
    rig.disk(10);
    assert_eq!(rig.clear(), vec![waiting]);
    assert_eq!(rig.free_gb(), 25);
}
