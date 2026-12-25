//! Clearing idle worktrees' build output (repos.md sections 3 and 5).

use serde_json::json;

use super::*;
use crate::config::park_clean::ParkCleanAfter;
use crate::gauges::{DiskGauge, Gauges};
use crate::ports::clock::fake::FakeClock;
use crate::ports::git::ClearedPath;
use crate::ports::job_runner::{JobKind, JobState};
use crate::store::testing::ticket;

/// Notes each ticket whose build output it clears, and frees `bytes` each,
/// all in the first path it is given.
struct FakeLanes {
    bytes: u64,
    cleared: Mutex<Vec<TicketId>>,
    /// The paths each clear was given.
    paths: Mutex<Vec<Option<Vec<String>>>>,
    /// Each ticket a pass started for.
    passes: Mutex<Vec<TicketId>>,
}

impl Lanes for FakeLanes {
    fn pass(&self, ticket: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        self.passes.lock().unwrap().push(ticket);
        // A pass that waits: a tick launches it, and the test settles it.
        Ok(Report {
            outcome: Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::RateLimited(Duration::ZERO),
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

    fn clear_build(
        &self,
        ticket: TicketId,
        paths: Option<&[String]>,
    ) -> Result<Vec<ClearedPath>, ConductorError> {
        self.cleared.lock().unwrap().push(ticket);
        self.paths
            .lock()
            .unwrap()
            .push(paths.map(<[String]>::to_vec));
        Ok(listed(paths)
            .iter()
            .enumerate()
            .map(|(at, path)| ClearedPath {
                path: path.clone(),
                bytes: if at == 0 { self.bytes } else { 0 },
                skipped: None,
            })
            .collect())
    }
}

/// The paths a clear reports: those given, or `target` for a repo that set
/// none.
fn listed(paths: Option<&[String]>) -> Vec<String> {
    paths.map_or_else(|| vec!["target".to_string()], <[String]>::to_vec)
}

struct Rig {
    dispatcher: Dispatcher,
    store: Store,
    clock: Arc<FakeClock>,
    shared: Arc<Shared>,
    lanes: Arc<FakeLanes>,
    _dir: TempDir,
}

const HOUR: u64 = 60 * 60;

fn rig(name: &str, bytes: u64) -> Rig {
    rig_with(name, bytes, |_| {})
}

/// A rig whose repos `set` changes first.
fn rig_with(name: &str, bytes: u64, set: impl Fn(&mut crate::config::Repo)) -> Rig {
    let (mut config, dir) = config(name);
    config.repos.values_mut().for_each(set);
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let lanes = Arc::new(FakeLanes {
        bytes,
        cleared: Mutex::new(Vec::new()),
        paths: Mutex::new(Vec::new()),
        passes: Mutex::new(Vec::new()),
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

    /// The timed rule and then the low-disk rule on each host, as a
    /// dispatcher tick runs them before its launches.
    fn clear(&self) -> Vec<TicketId> {
        self.dispatcher.clear_builds(self.clock.now());
        assert_eq!(
            *self.lanes.passes.lock().unwrap(),
            Vec::<TicketId>::new(),
            "cleanup started a pass"
        );
        std::mem::take(&mut *self.lanes.cleared.lock().unwrap())
    }

    /// A dispatcher tick, through placement and admission as it runs
    /// before its launches: what it launched, and what its reclamation
    /// cleared.
    fn tick(&mut self) -> (Vec<TicketId>, Vec<TicketId>) {
        let launched = self.dispatcher.tick().unwrap();
        self.dispatcher.settle();
        (
            launched,
            std::mem::take(&mut *self.lanes.cleared.lock().unwrap()),
        )
    }

    /// The low-disk rule, as a build about to take its slot runs it.
    fn clear_low(&self) -> Vec<TicketId> {
        let clear = |ticket, paths: Option<&[String]>| {
            self.lanes
                .clear_build(ticket, paths)
                .map_err(|e| e.to_string())
        };
        self.clearing(&clear).low_disk("lane-host");
        std::mem::take(&mut *self.lanes.cleared.lock().unwrap())
    }

    fn clearing<'a>(
        &'a self,
        clear: &'a crate::dispatcher::builds::ClearFn<'a>,
    ) -> crate::dispatcher::builds::Clearing<'a> {
        crate::dispatcher::builds::Clearing {
            store: &self.store,
            config: &self.dispatcher.config,
            shared: &self.shared,
            clear,
        }
    }

    /// A ticket with a worktree on lane-host and one job that ended now.
    fn worktree(&self, title: &str) -> TicketId {
        let id = ticket(&self.store, title, &[]).id;
        self.event(id, "claim.done", claimed());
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
        self.event(
            id,
            "parked",
            json!({"reason": "needs_owner", "step": "build", "seen": "", "logs": []}),
        );
    }

    fn disk(&self, free_gb: u64) {
        self.disk_on(free_gb, 20, 30);
    }

    /// The host's reading with its own floor and `clear_below_gb`.
    fn disk_on(&self, free_gb: u64, min_free_gb: u64, clear_below_gb: u64) {
        self.shared.slots("lane-host").set_gauges(Some(Gauges {
            disks: vec![DiskGauge {
                path: "/lanes".to_string(),
                free_gb,
                min_free_gb,
                lanes: true,
                unreadable: false,
            }],
            memory: None,
            mem_pressure: None,
            min_avail_mem_pct: 0,
            max_mem_pressure: None,
            clear_below_gb,
            ..Default::default()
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
    rig.event(
        closing,
        "close.requested",
        json!({"reason": "abandon", "by": "owner"}),
    );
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
    assert_eq!(reasons, ["park"]);
    assert_eq!(*rig.lanes.paths.lock().unwrap(), [None, None]);
}

/// The repo's `park_clean_after` and `park_clean`: a park past 6 hours
/// loses each listed directory, recorded per path; one under it keeps them.
#[test]
fn a_park_past_park_clean_after_clears_the_listed_paths() {
    let rig = rig_with("builds-park-clean", 7, |repo| {
        repo.park_clean = Some(vec!["target".to_string(), "app/target".to_string()]);
        repo.park_clean_after = ParkCleanAfter(Duration::from_secs(6 * HOUR));
    });
    let early = rig.worktree("parked early");
    rig.park(early);
    rig.advance(2 * HOUR);
    let late = rig.worktree("parked late");
    rig.park(late);
    rig.advance(3 * HOUR);
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
    rig.advance(HOUR);
    assert_eq!(rig.clear(), vec![early]);
    assert_eq!(
        *rig.lanes.paths.lock().unwrap(),
        [Some(vec!["target".to_string(), "app/target".to_string()])]
    );
    let cleared: Vec<serde_json::Value> = rig
        .store
        .events(early)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == crate::store::BUILD_CLEARED)
        .map(|event| event.payload)
        .collect();
    assert_eq!(
        cleared,
        [
            json!({ "bytes": 7, "why": "park", "path": "target" }),
            json!({ "bytes": 0, "why": "park", "path": "app/target" }),
        ]
    );
    rig.advance(2 * HOUR);
    assert_eq!(rig.clear(), vec![late]);
}

/// An unpark before `park_clean_after` clears nothing, and a later park
/// starts a new clock.
#[test]
fn an_unpark_before_park_clean_after_clears_nothing() {
    let rig = rig_with("builds-park-clean-unpark", 0, |repo| {
        repo.park_clean_after = ParkCleanAfter(Duration::from_secs(6 * HOUR));
    });
    let id = rig.worktree("unparked");
    rig.park(id);
    rig.advance(5 * HOUR);
    rig.event(id, "unparked", json!({}));
    rig.advance(5 * HOUR);
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
    rig.park(id);
    rig.advance(5 * HOUR);
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
    rig.advance(HOUR);
    assert_eq!(rig.clear(), vec![id]);
}

/// A clear that deleted nothing (each path missing or skipped) is still
/// recorded, with no path, so the worktree is not cleared again until its
/// next job.
#[test]
fn a_clear_that_deleted_nothing_is_recorded_once() {
    let rig = rig("builds-nothing", 0);
    let id = rig.worktree("closing");
    rig.event(
        id,
        "close.requested",
        json!({"reason": "abandon", "by": "owner"}),
    );
    let skip = |_: TicketId, paths: Option<&[String]>| {
        Ok(listed(paths)
            .iter()
            .map(|path| ClearedPath {
                path: path.clone(),
                bytes: 0,
                skipped: Some("holds tracked files".to_string()),
            })
            .collect())
    };
    rig.clearing(&skip).timed(rig.clock.now());
    rig.clearing(&skip).timed(rig.clock.now());
    let cleared: Vec<serde_json::Value> = rig
        .store
        .events(id)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == crate::store::BUILD_CLEARED)
        .map(|event| event.payload)
        .collect();
    assert_eq!(
        cleared,
        [json!({ "bytes": 0, "why": "closed", "path": null, "left": 1 })]
    );
}

/// A park's clear that left a path whole is tried again at close, and a
/// park's clear is not repeated while the ticket stays parked.
#[test]
fn a_path_skipped_at_a_park_is_tried_again_at_close() {
    let rig = rig("builds-retry", 0);
    let id = rig.worktree("parked then closed");
    rig.park(id);
    rig.advance(24 * HOUR);
    let skip = |_: TicketId, paths: Option<&[String]>| {
        Ok(listed(paths)
            .iter()
            .map(|path| ClearedPath {
                path: path.clone(),
                bytes: 0,
                skipped: Some("holds no CACHEDIR.TAG at its top".to_string()),
            })
            .collect())
    };
    rig.clearing(&skip).timed(rig.clock.now());
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
    // Still parked: tried again after another delay, not before.
    rig.advance(23 * HOUR);
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
    rig.advance(HOUR);
    assert_eq!(rig.clear(), vec![id]);
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
    rig.event(
        id,
        "close.requested",
        json!({"reason": "abandon", "by": "owner"}),
    );
    assert_eq!(rig.clear(), vec![id]);
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
}

/// A park that was cleaned, then unparked and parked again with no job
/// between, is a new park with its own clock: it clears again.
#[test]
fn a_repark_without_a_job_clears_again_after_the_delay() {
    let rig = rig_with("builds-repark", 0, |repo| {
        repo.park_clean_after = ParkCleanAfter(Duration::from_secs(6 * HOUR));
    });
    let id = rig.worktree("reparked");
    rig.park(id);
    rig.advance(6 * HOUR);
    assert_eq!(rig.clear(), vec![id]);
    rig.event(id, "unparked", json!({}));
    rig.park(id);
    rig.advance(5 * HOUR);
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
    rig.advance(HOUR);
    assert_eq!(rig.clear(), vec![id]);
}

/// A low-disk clear that left every path whole does not shut the worktree
/// out of the next ones: it is tried again once a delay has passed.
#[test]
fn a_low_disk_clear_that_skipped_every_path_is_tried_again_later() {
    let rig = rig("builds-low-retry", 0);
    let id = rig.worktree("skipped");
    rig.disk(10);
    let skip = |_: TicketId, paths: Option<&[String]>| {
        Ok(listed(paths)
            .iter()
            .map(|path| ClearedPath {
                path: path.clone(),
                bytes: 0,
                skipped: Some("holds no CACHEDIR.TAG at its top".to_string()),
            })
            .collect())
    };
    rig.clearing(&skip).low_disk("lane-host");
    assert_eq!(rig.clear_low(), Vec::<TicketId>::new());
    rig.advance(24 * HOUR);
    assert_eq!(rig.clear_low(), vec![id]);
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
    assert_eq!(rig.clear_low(), Vec::<TicketId>::new());
    rig.disk(10);
    assert_eq!(rig.clear_low(), vec![older, newer]);
    assert_eq!(rig.free_gb(), 40);
    rig.disk(10);
    assert_eq!(rig.clear_low(), vec![waiting]);
    assert_eq!(rig.free_gb(), 25);
}

/// A host below `min_free_gb` is held by its guard, so no build reaches
/// the clear before its slot: the tick clears it anyway, through placement
/// and admission, parked before waiting, until the disk is back above,
/// which lifts the guard and lets the waiting lane launch.
#[test]
fn a_tick_clears_a_guarded_host_with_no_pass_running() {
    let mut rig = rig("builds-guarded", 15_000_000_000);
    let waiting = rig.worktree("waiting");
    rig.advance(HOUR);
    let parked = rig.worktree("parked");
    rig.park(parked);
    rig.disk(10);
    assert!(rig.shared.slots("lane-host").past_a_limit().is_some());
    // Held before the tick: neither placement nor admission lets the
    // waiting lane in.
    let row = rig.store.ticket(waiting).unwrap();
    assert!(matches!(
        placement(
            &rig.store,
            &rig.dispatcher.config,
            &rig.shared,
            &row,
            &mut |_| Fit::Fits
        ),
        Ok(Err(_))
    ));
    assert!(
        admission(
            &rig.store,
            &rig.dispatcher.config,
            &*rig.lanes,
            &rig.shared,
            waiting,
            None,
            &mut Default::default(),
        )
        .unwrap()
        .is_err()
    );
    let (launched, cleared) = rig.tick();
    assert_eq!(cleared, vec![parked, waiting]);
    assert_eq!(rig.free_gb(), 40);
    assert!(rig.shared.slots("lane-host").past_a_limit().is_none());
    assert_eq!(launched, vec![waiting]);
    let reasons: Vec<String> = rig
        .store
        .events(waiting)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == crate::store::BUILD_CLEARED)
        .map(|event| event.payload["why"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(reasons, ["low disk"]);
}

/// Finding 2289's case (D-438-2): a lanes-disk floor of 50 GB,
/// `clear_below_gb` of 30, and 40 free. The host is held for disk though
/// the reading is not below `clear_below_gb`, and the tick still clears
/// through placement and admission, with no pass running: the threshold is
/// the higher of the two.
#[test]
fn a_tick_clears_a_host_held_above_clear_below_gb() {
    let mut rig = rig("builds-held-above-clear", 15_000_000_000);
    let older = rig.worktree("older parked");
    rig.advance(HOUR);
    let newer = rig.worktree("newer parked");
    rig.park(newer);
    rig.park(older);
    let ready = ticket(&rig.store, "ready", &[]).id;
    rig.disk_on(40, 50, 30);
    assert!(rig.shared.slots("lane-host").past_a_limit().is_some());
    // Held before the tick: placement holds the ready ticket on the disk
    // guard.
    let row = rig.store.ticket(ready).unwrap();
    assert!(matches!(
        placement(
            &rig.store,
            &rig.dispatcher.config,
            &rig.shared,
            &row,
            &mut |_| Fit::Fits
        ),
        Ok(Err(_))
    ));
    let (launched, cleared) = rig.tick();
    assert_eq!(cleared, vec![older]);
    assert_eq!(rig.free_gb(), 55);
    assert!(rig.shared.slots("lane-host").past_a_limit().is_none());
    assert_eq!(launched, vec![ready]);
}

/// A host above the floor and above `clear_below_gb` clears nothing on a
/// tick, while its launches go through as before.
#[test]
fn a_tick_with_room_clears_nothing() {
    let mut rig = rig("builds-room", 15_000_000_000);
    let parked = rig.worktree("parked");
    rig.park(parked);
    let waiting = rig.worktree("waiting");
    let ready = ticket(&rig.store, "ready", &[]).id;
    rig.disk_on(60, 50, 30);
    assert!(rig.shared.slots("lane-host").past_a_limit().is_none());
    let (launched, cleared) = rig.tick();
    assert_eq!(cleared, Vec::<TicketId>::new());
    assert_eq!(rig.free_gb(), 60);
    let mut launched = launched;
    launched.sort();
    let mut want = vec![waiting, ready];
    want.sort();
    assert_eq!(launched, want);
    for id in [parked, waiting, ready] {
        assert!(
            rig.store
                .events(id)
                .unwrap()
                .iter()
                .all(|event| event.name != crate::store::BUILD_CLEARED),
            "{id} was cleared"
        );
    }
}

/// A closed ticket keeps its worktree when it was returned, not merged: it
/// loses its build output at once, and only once.
#[test]
fn a_closed_ticket_with_its_worktree_loses_its_build_once() {
    let rig = rig("builds-closed", 0);
    let returned = rig.worktree("returned");
    rig.worktree("waiting");
    rig.store.close_ticket(returned).unwrap();
    assert_eq!(rig.clear(), vec![returned]);
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
    // A closed ticket whose worktree is gone has nothing to clear.
    let removed = rig.worktree("removed");
    rig.event(removed, "after_merge.worktree_removed", json!({}));
    rig.store.close_ticket(removed).unwrap();
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
}

/// A claim that made the worktree and was interrupted before `claim.done`
/// has a `placed` record and no job: its park clears a day on.
#[test]
fn a_worktree_made_before_its_claim_was_done_is_cleared_too() {
    let rig = rig("builds-placed", 0);
    let id = ticket(&rig.store, "interrupted", &[]).id;
    rig.event(id, "placed", json!({ "host": "lane-host" }));
    rig.park(id);
    rig.advance(25 * HOUR);
    assert_eq!(rig.clear(), vec![id]);
}

/// A close request that parked and was cancelled by an unpark is ordinary
/// work again: the next build's output stays. Another pass's park after the
/// request leaves the ticket closing (t-895).
#[test]
fn a_cancelled_close_request_does_not_keep_a_ticket_closing() {
    let rig = rig("builds-cancelled", 0);
    let id = rig.worktree("cancelled close");
    rig.event(
        id,
        "close.requested",
        json!({"reason": "abandon", "by": "owner"}),
    );
    // The close's own park: its save failed at `after_merge`.
    let park = json!({ "reason": "job_failed", "step": "after_merge" });
    rig.event(id, "parked", park);
    rig.event(id, "unparked", json!({}));
    assert_eq!(rig.clear(), Vec::<TicketId>::new());
    let reopened = rig.worktree("reopened");
    rig.event(
        reopened,
        "close.requested",
        json!({"reason": "abandon", "by": "owner"}),
    );
    let other = rig.worktree("parked by another pass");
    rig.event(
        other,
        "close.requested",
        json!({"reason": "abandon", "by": "owner"}),
    );
    rig.park(other);
    rig.event(other, "unparked", json!({}));
    assert_eq!(rig.clear(), vec![reopened, other]);
}

/// A clear of a day-old park counts its bytes in the host's reading, so the
/// low-disk rule that follows sees the room and keeps the waiting lane.
#[test]
fn a_timed_clear_counts_its_bytes_in_the_reading() {
    let rig = rig("builds-credit", 20_000_000_000);
    let parked = rig.worktree("parked");
    let waiting = rig.worktree("waiting");
    rig.park(parked);
    rig.advance(25 * HOUR);
    rig.disk(15);
    assert_eq!(rig.clear(), vec![parked]);
    assert_eq!(rig.free_gb(), 35);
    assert_eq!(rig.clear_low(), Vec::<TicketId>::new());
    let events = rig.store.events(waiting).unwrap();
    assert!(events.iter().all(|e| e.name != crate::store::BUILD_CLEARED));
}

/// Clears of less than a GB each add up: from 29 GB, two of 600 MB are
/// enough for 30, and the third worktree keeps its build.
#[test]
fn clears_of_part_of_a_gb_are_counted_together() {
    let rig = rig("builds-fractions", 600_000_000);
    for title in ["a", "b", "c"] {
        rig.worktree(title);
        rig.advance(HOUR);
    }
    rig.disk(29);
    assert_eq!(rig.clear_low().len(), 2);
    assert_eq!(rig.free_gb(), 30);
}

/// A heartbeat that arrives while a clear runs is the reading the clear's
/// bytes are added to, not one it is written back over.
#[test]
fn a_heartbeat_during_a_clear_is_not_overwritten() {
    let rig = rig("builds-heartbeat", 0);
    rig.worktree("waiting");
    rig.disk(15);
    let clear = |_: TicketId, _: Option<&[String]>| {
        rig.disk(5);
        Ok(vec![ClearedPath {
            path: "target".to_string(),
            bytes: 3_000_000_000,
            skipped: None,
        }])
    };
    rig.clearing(&clear).low_disk("lane-host");
    assert_eq!(rig.free_gb(), 8);
}

/// A job that starts after the idle list was read, before its ticket's
/// clear, is seen under the ticket's fence: its build output stays.
#[test]
fn a_job_started_while_the_clear_waits_for_the_fence_keeps_its_build() {
    let rig = rig("builds-fence", 0);
    let id = rig.worktree("starting");
    rig.park(id);
    rig.advance(25 * HOUR);
    let stop = rig.shared.starts.stop(id);
    let (config, shared, clock, lanes) = (
        rig.dispatcher.config.clone(),
        rig.shared.clone(),
        rig.clock.clone(),
        rig.lanes.clone(),
    );
    let clearing = std::thread::spawn(move || {
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let clear = |ticket, paths: Option<&[String]>| {
            lanes
                .clear_build(ticket, paths)
                .map_err(|error| error.to_string())
        };
        crate::dispatcher::builds::Clearing {
            store: &store,
            config: &config,
            shared: &shared,
            clear: &clear,
        }
        .timed(clock.now());
        std::mem::take(&mut *lanes.cleared.lock().unwrap())
    });
    // The clear has read its idle list and waits for the fence.
    rig.shared.starts.until_a_stop_waits(id, || false);
    let run = rig.store.start_run(id, "lane-host").unwrap();
    rig.store.new_job(run, id, JobKind::Build).unwrap();
    drop(stop);
    assert_eq!(clearing.join().unwrap(), Vec::<TicketId>::new());
}

/// Two in-process hosts share one worktrees filesystem and both read 10 GB
/// free under a 30 GB threshold. The first host's clear frees 25 GB, which
/// is on the shared disk, so the second host must clear nothing; its own
/// gauge never saw the bytes.
#[test]
fn a_clear_on_one_host_counts_for_a_host_sharing_its_disk() {
    let mut rig = rig("builds-shared-disk", 25_000_000_000);
    let first = rig.dispatcher.config.hosts["lane-host"].clone();
    rig.dispatcher
        .config
        .hosts
        .insert("other-host".to_string(), first);
    let a = rig.worktree("first host's");
    let b = ticket(&rig.store, "second host's", &[]).id;
    rig.event(b, "claim.done", claimed());
    rig.event(b, "placed", json!({ "host": "other-host" }));
    let run = rig.store.start_run(b, "other-host").unwrap();
    let job = rig.store.new_job(run, b, JobKind::Build).unwrap();
    rig.store
        .finish_job(job.id, JobState::Succeeded, "", None)
        .unwrap();
    rig.park(a);
    rig.park(b);
    rig.disk(10);
    rig.shared
        .slots("other-host")
        .set_gauges(rig.shared.slots("lane-host").gauges());
    let clear = |ticket, paths: Option<&[String]>| {
        rig.lanes
            .clear_build(ticket, paths)
            .map_err(|e| e.to_string())
    };
    rig.clearing(&clear).low_disk("lane-host");
    rig.clearing(&clear).low_disk("other-host");
    assert_eq!(*rig.lanes.cleared.lock().unwrap(), vec![a]);
}

/// Two hosts sharing the disk both read low, and the second's low-disk
/// clear starts while the first is deleting: it waits for the first's
/// credit, sees the disk back above, and clears nothing.
#[test]
fn a_host_clearing_at_the_same_time_waits_for_the_credit_on_a_shared_disk() {
    let mut rig = rig("builds-shared-disk-concurrent", 25_000_000_000);
    let first = rig.dispatcher.config.hosts["lane-host"].clone();
    rig.dispatcher
        .config
        .hosts
        .insert("other-host".to_string(), first);
    let a = rig.worktree("first host's");
    let b = ticket(&rig.store, "second host's", &[]).id;
    rig.event(b, "claim.done", claimed());
    rig.event(b, "placed", json!({ "host": "other-host" }));
    let run = rig.store.start_run(b, "other-host").unwrap();
    let job = rig.store.new_job(run, b, JobKind::Build).unwrap();
    rig.store
        .finish_job(job.id, JobState::Succeeded, "", None)
        .unwrap();
    rig.park(a);
    rig.park(b);
    rig.disk(10);
    rig.shared
        .slots("other-host")
        .set_gauges(rig.shared.slots("lane-host").gauges());
    let config = rig.dispatcher.config.clone();
    let clock = rig.clock.clone();
    let shared = rig.shared.clone();
    let lanes = rig.lanes.clone();
    let mut second = None;
    let slow = |ticket, paths: Option<&[String]>| {
        // The second host's check begins while this deletion runs.
        second = Some(std::thread::spawn({
            let (config, clock, shared, lanes) =
                (config.clone(), clock.clone(), shared.clone(), lanes.clone());
            move || {
                let store = Store::open(&config.database, clock).unwrap();
                let clear = |t, paths: Option<&[String]>| {
                    lanes.clear_build(t, paths).map_err(|e| e.to_string())
                };
                crate::dispatcher::builds::Clearing {
                    store: &store,
                    config: &config,
                    shared: &shared,
                    clear: &clear,
                }
                .low_disk("other-host");
            }
        }));
        std::thread::sleep(Duration::from_millis(300));
        rig.lanes
            .clear_build(ticket, paths)
            .map_err(|e| e.to_string())
    };
    let slow = std::cell::RefCell::new(slow);
    let clear = |ticket, paths: Option<&[String]>| (slow.borrow_mut())(ticket, paths);
    rig.clearing(&clear).low_disk("lane-host");
    second.take().unwrap().join().unwrap();
    assert_eq!(*rig.lanes.cleared.lock().unwrap(), vec![a]);
}

/// Every tick looks for idle worktrees, so a closed ticket whose worktree is
/// gone costs none of its record, and one made again is found (t-1748).
#[test]
fn looking_for_idle_worktrees_reads_no_record_of_a_removed_one() {
    let mut rig = rig("builds-record", 0);
    let work = crate::store::testing::count_work(&mut rig.store);
    let kept = rig.worktree("kept");
    let idle = |rig: &Rig| {
        let before = work.taken().1;
        let found: Vec<TicketId> = crate::dispatcher::builds::idle_worktrees(
            &rig.store,
            &rig.dispatcher.config,
            &Default::default(),
        )
        .unwrap()
        .iter()
        .map(|worktree| worktree.ticket)
        .collect();
        (found, work.taken().1 - before)
    };
    let (_, alone) = idle(&rig);
    let gone: Vec<TicketId> = (0..20)
        .map(|n| rig.worktree(&format!("gone {n}")))
        .collect();
    rig.store
        .atomically(|| {
            for id in &gone {
                for n in 0..200 {
                    rig.store.append_event(*id, "other", &json!({ "n": n }))?;
                }
                rig.store
                    .append_event(*id, "after_merge.worktree_removed", &json!({}))?;
            }
            Ok::<_, StoreError>(())
        })
        .unwrap();
    let (found, steps) = idle(&rig);
    assert_eq!(found, vec![kept]);
    assert!(
        steps <= alone + 3,
        "{alone}k steps alone, {steps}k beside 20 removed worktrees"
    );
    rig.event(gone[0], "worktree.rerooted", json!({}));
    assert_eq!(idle(&rig).0, vec![kept, gone[0]]);
}

/// A `claim.done` payload that parses.
fn claimed() -> serde_json::Value {
    json!({
        "holder": "earlier",
        "worktree": {"path": "worktrees/earlier", "branch": "yard/earlier"},
    })
}
