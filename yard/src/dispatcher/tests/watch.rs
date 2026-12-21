//! The watch through a tick (pipeline.md, "The watch"; D-1148-1): what no
//! event triggers reaches the role `[alerts]` routes it to, once, and a
//! quiet watch writes nothing.

use std::time::Duration;

use serde_json::json;

use super::*;

/// A pass that takes its claim on the host it was placed on, as the
/// conductor's does, then waits on another pass: a launched ticket keeps
/// taking a lane after its pass thread ends (t-1264).
struct Claiming {
    config: Config,
    clock: Arc<dyn Clock>,
}

impl Lanes for Claiming {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        let host = shared.lock().on_host.get(&id).cloned();
        let host = host.unwrap_or_else(|| self.config.service.host.clone());
        let store = Store::open_configured(&self.config, self.clock.clone()).unwrap();
        let _ = store.claim(id, &holder(&host), Duration::from_secs(2 * 3600));
        WaitingOnPass.pass(id, shared)
    }

    fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError> {
        WaitingOnPass.main_ci(repo)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in the watch tests")
    }
}

struct Watched {
    fake: Arc<crate::ports::clock::fake::FakeClock>,
    dispatcher: Dispatcher,
    store: Store,
}

impl Watched {
    fn new(name: &str) -> (Watched, TempDir) {
        let dir = TempDir::new("disp", name);
        let config = Config::parse(&crate::config::testing::text("yard.db"), dir.path()).unwrap();
        (Watched::with(config, name), dir)
    }

    fn with(config: Config, _name: &str) -> Watched {
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let shared = Arc::new(Shared::new(1));
        let lanes = Claiming {
            config: config.clone(),
            clock: clock.clone(),
        };
        let dispatcher =
            Dispatcher::new(config.clone(), clock.clone(), Arc::new(lanes), shared).unwrap();
        let store = Store::open(&config.database, clock).unwrap();
        Watched {
            fake,
            dispatcher,
            store,
        }
    }

    fn tick_after(&mut self, minutes: u64) {
        self.fake.advance(Duration::from_secs(minutes * 60));
        self.dispatcher.tick().unwrap();
        // The tick's passes end before the test reads what they left.
        self.dispatcher.settle();
    }

    /// The alerts flywheel, the default route of the watch's keys, has.
    fn alerts(&self) -> Vec<String> {
        self.store
            .read_posts(&crate::store::PostFilter {
                addressee: "flywheel",
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.addressee == "flywheel")
            .map(|post| post.body)
            .collect()
    }

    /// A model job for `id` takes a job slot on the first host, as a
    /// running job does.
    fn run_job(&self, id: TicketId) {
        let host = self.dispatcher.config.hosts.keys().next().unwrap().clone();
        let ask = crate::service::gate::JobAsk {
            ticket: Some(id),
            repo: self.store.ticket(id).unwrap().repo,
            fix: false,
        };
        let rank = crate::service::gate::Rank {
            level: self.store.ticket(id).unwrap().priority,
            not_fix: true,
            fixes_main_at: None,
            urgent_at: None,
            unmarked: true,
            unclaimed: false,
            claimed_at: None,
            ticket: id,
        };
        self.dispatcher
            .shared
            .slots(&host)
            .take_job(&format!("job-{id}"), &ask, rank, &Default::default())
            .unwrap();
    }

    fn open(&self) -> Vec<String> {
        self.store
            .open_conditions()
            .unwrap()
            .into_iter()
            .map(|open| open.name)
            .collect()
    }
}

/// A ticket whose job died with its PR open has no event after: within an
/// hour its stall reaches the coordinator's route, once, and its next event
/// clears it.
#[test]
fn a_ticket_with_its_pr_open_and_no_event_for_45_minutes_is_alerted_once() {
    let (mut watched, _dir) = Watched::new("watch-stall");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    watched.tick_after(0);
    watched.tick_after(44);
    assert_eq!(watched.alerts(), Vec::<String>::new());
    watched.tick_after(2);
    let stall = format!("stall:{id}");
    let alerts = watched.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].starts_with(&format!(
            "Wait {stall}: no event for 45 minutes\n\n{id} has had no event"
        )),
        "{alerts:?}"
    );
    assert!(alerts[0].contains("open_pr.done"), "{alerts:?}");
    watched.tick_after(30);
    assert_eq!(watched.alerts().len(), 1, "one alert until it clears");
    watched
        .store
        .append_event(id, "wait_ci.done", &json!({"commit": "abc"}))
        .unwrap();
    watched.tick_after(2);
    assert!(!watched.open().contains(&stall), "{:?}", watched.open());
}

/// The same park reason twice in a row reaches the route at once, and a
/// close of the ticket clears it.
#[test]
fn the_same_park_reason_twice_is_alerted_as_churn() {
    let (mut watched, _dir) = Watched::new("watch-churn");
    let id = ticket(&watched.store, "a", &[]).id;
    let park = json!({"step": "build", "reason": "tests_failed", "seen": "", "logs": []});
    for name in ["parked", "unparked", "parked"] {
        let payload = if name == "parked" {
            park.clone()
        } else {
            json!({})
        };
        watched.store.append_event(id, name, &payload).unwrap();
    }
    watched.tick_after(0);
    let alerts = watched.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].contains(&format!("churn:{id}")) && alerts[0].contains("both tests_failed"),
        "{alerts:?}"
    );
    watched.tick_after(2);
    assert_eq!(watched.alerts().len(), 1);
}

/// A quiet watch, nothing holding, writes no post and opens nothing.
#[test]
fn a_quiet_watch_writes_nothing() {
    let (mut watched, _dir) = Watched::new("watch-quiet");
    for minutes in [0, 46, 60] {
        watched.tick_after(minutes);
    }
    assert_eq!(watched.alerts(), Vec::<String>::new());
    assert_eq!(watched.open(), Vec::<String>::new());
}

/// A job that runs with no event for 45 minutes, before any PR: the ticket,
/// found by its running job, is alerted once, and cleared by its next event.
#[test]
fn a_running_job_with_no_pr_and_no_event_for_45_minutes_is_alerted_once() {
    let (mut watched, _dir) = Watched::new("watch-running");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "claim.done", &json!({}))
        .unwrap();
    watched.run_job(id);
    watched.tick_after(0);
    watched.tick_after(44);
    assert_eq!(watched.alerts(), Vec::<String>::new());
    watched.tick_after(2);
    let alerts = watched.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains(&format!("stall:{id}")), "{alerts:?}");
    watched.tick_after(10);
    assert_eq!(watched.alerts().len(), 1, "one alert until it clears");
    watched
        .store
        .append_event(id, "build.done", &json!({}))
        .unwrap();
    watched.tick_after(2);
    assert!(!watched.open().contains(&format!("stall:{id}")));
}

/// t-1167: a running job whose job dir's `events.jsonl` was written inside the
/// window is live, whatever the ticket's own last event says.
#[test]
fn a_running_job_still_writing_events_is_not_a_stall() {
    let (mut watched, dir) = Watched::new("watch-live-job");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "claim.done", &json!({}))
        .unwrap();
    watched.run_job(id);
    let run = watched.store.start_run(id, "mac").unwrap();
    let job = watched
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    // The handle is the job's key, as the runner returns it: the dir is
    // under `[jobs] state`.
    let jobdir = dir.path().join("jobs").join(&job.key);
    std::fs::create_dir_all(&jobdir).unwrap();
    let events = jobdir.join("events.jsonl");
    std::fs::write(&events, "{\"type\":\"usage\"}\n").unwrap();
    // Written 10 minutes before the alert, by the fake clock.
    std::fs::File::options()
        .write(true)
        .open(&events)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_millis(1_000 + 36 * 60_000))
        .unwrap();
    watched.store.set_job_handle(job.id, &job.key).unwrap();
    watched.tick_after(0);
    watched.tick_after(46);
    assert_eq!(watched.alerts(), Vec::<String>::new());
}

/// t-1167: a running job whose job dir's `events.jsonl` was last written
/// past the window, and no ticket event inside it, is stalled.
#[test]
fn a_running_job_quiet_past_the_window_is_a_stall() {
    let (mut watched, dir) = Watched::new("watch-quiet-job");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "claim.done", &json!({}))
        .unwrap();
    watched.run_job(id);
    let run = watched.store.start_run(id, "mac").unwrap();
    let job = watched
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    let jobdir = dir.path().join("jobs").join(&job.key);
    std::fs::create_dir_all(&jobdir).unwrap();
    let events = jobdir.join("events.jsonl");
    std::fs::write(&events, "{\"type\":\"usage\"}\n").unwrap();
    // Written at the fake clock's start, so 46 minutes old at the alert.
    std::fs::File::options()
        .write(true)
        .open(&events)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_millis(1_000))
        .unwrap();
    watched.store.set_job_handle(job.id, &job.key).unwrap();
    watched.tick_after(0);
    watched.tick_after(46);
    let alerts = watched.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains(&format!("stall:{id}")), "{alerts:?}");
    assert!(
        alerts[0].contains("last wrote 46 minutes ago"),
        "{alerts:?}"
    );
}

/// t-1167: a job on a worker is judged by the last event its session log
/// stored in `yardd`, inside the window here, so no stall.
#[test]
fn a_running_job_whose_stored_session_log_is_fresh_is_not_a_stall() {
    let (mut watched, _dir) = Watched::new("watch-remote-job");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "claim.done", &json!({}))
        .unwrap();
    watched.run_job(id);
    let run = watched.store.start_run(id, "mac").unwrap();
    let job = watched
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Review)
        .unwrap();
    watched.tick_after(0);
    watched.tick_after(40);
    let at = 1_000 + 40 * 60_000;
    watched
        .store
        .log_append(&job.key, 0, &[json!({"kind": "usage", "at": at})])
        .unwrap();
    watched.tick_after(6);
    assert_eq!(watched.alerts(), Vec::<String>::new());
}

/// t-1163: a ticket held with a stale claim and its PR open runs no job and
/// waits on its hold; that is no stall.
#[test]
fn a_held_ticket_with_a_stale_claim_is_not_a_stall() {
    let (mut watched, _dir) = Watched::new("watch-held");
    let id = ticket(&watched.store, "a", &[]).id;
    let host = watched
        .dispatcher
        .config
        .hosts
        .keys()
        .next()
        .unwrap()
        .clone();
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    watched
        .store
        .claim(id, &holder(&host), Duration::from_secs(60))
        .unwrap();
    watched.fake.advance(Duration::from_secs(120));
    let until = Timestamp(watched.fake.now().0 + 30 * 86_400_000);
    watched
        .store
        .hold(id, &crate::store::Hold::Date { until })
        .unwrap();
    watched.tick_after(0);
    watched.tick_after(60);
    assert_eq!(watched.alerts(), Vec::<String>::new());
    assert!(!watched.open().contains(&format!("stall:{id}")));
}

/// t-1160: a hand-run ticket holds a claim but has no running job and no
/// open PR; that is no dead job, so it is no stall.
#[test]
fn a_stale_claim_with_no_running_job_and_no_pr_is_not_a_stall() {
    let (mut watched, _dir) = Watched::new("watch-hand-run");
    let id = ticket(&watched.store, "a", &[]).id;
    let host = watched
        .dispatcher
        .config
        .hosts
        .keys()
        .next()
        .unwrap()
        .clone();
    watched
        .store
        .append_event(id, "claim.done", &json!({}))
        .unwrap();
    watched
        .store
        .claim(id, &holder(&host), Duration::from_secs(60))
        .unwrap();
    watched.tick_after(0);
    watched.tick_after(60);
    assert_eq!(watched.alerts(), Vec::<String>::new());
    assert!(!watched.open().contains(&format!("stall:{id}")));
}

/// A ticket held on another wait condition for over 45 minutes with no
/// event is stalled all the same: the other alert's age does not hide it.
#[test]
fn a_ticket_held_on_a_condition_for_45_minutes_is_still_stalled() {
    let (mut watched, _dir) = Watched::new("watch-held");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    watched.tick_after(0);
    watched.store.condition_open("ci:repo", None).unwrap();
    watched.store.condition_hold("ci:repo", id).unwrap();
    watched.tick_after(10);
    assert_eq!(watched.alerts(), Vec::<String>::new(), "young: no stall");
    watched.tick_after(40);
    let alerts = watched.alerts();
    assert!(
        alerts
            .iter()
            .any(|alert| alert.contains(&format!("stall:{id}"))),
        "{alerts:?}"
    );
}

/// Park churn ends with its episode: an unpark clears it, and the same two
/// parks again raise it afresh.
#[test]
fn park_churn_clears_on_unpark_and_alerts_again_on_recurrence() {
    let (mut watched, _dir) = Watched::new("watch-churn-again");
    let id = ticket(&watched.store, "a", &[]).id;
    let park = json!({"step": "build", "reason": "tests_failed", "seen": "", "logs": []});
    let churn = format!("churn:{id}");
    for name in ["parked", "parked"] {
        watched.store.append_event(id, name, &park).unwrap();
    }
    watched.tick_after(0);
    assert_eq!(watched.alerts().len(), 1);
    watched
        .store
        .append_event(id, "unparked", &json!({}))
        .unwrap();
    watched.tick_after(2);
    assert!(!watched.open().contains(&churn), "{:?}", watched.open());
    watched.store.append_event(id, "parked", &park).unwrap();
    watched.tick_after(2);
    assert_eq!(watched.alerts().len(), 2, "{:?}", watched.alerts());
}

/// Free lanes on host B do not count a ticket pinned to busy host A, nor
/// one B's repo list does not serve; a ticket B may take does.
#[test]
fn idle_counts_only_a_ticket_the_host_could_take() {
    let dir = TempDir::new("disp", "watch-idle");
    let mut config = Config::parse(&crate::config::testing::text("yard.db"), dir.path()).unwrap();
    let a = config.hosts.keys().next().unwrap().clone();
    let second = config.hosts[&a].clone();
    config.hosts.insert("fit-host".to_string(), second);
    let mut watched = Watched::with(config, "watch-idle");
    let pinned_a = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(pinned_a, "placed", &json!({"host": a}))
        .unwrap();
    watched.tick_after(0);
    let wait = Waiting::new(crate::store::Reason::LaneCap).on(a.clone());
    watched.store.wait_set(pinned_a, &wait).unwrap();
    watched.fake.advance(Duration::from_secs(11 * 60));
    // Both hosts have lanes free; A's ticket is pinned to A, so only A is idle.
    watched.dispatcher.watch_now().unwrap();
    let names = watched.open();
    assert!(names.contains(&format!("idle:{a}")), "{names:?}");
    assert!(!names.contains(&"idle:fit-host".to_string()), "{names:?}");
    let alerts = watched.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
}

/// t-1235: a lane freed by a merge seconds ago, with a queue 30 minutes old,
/// raises no idle alert; the same lane still free 10 minutes on does.
#[test]
fn idle_waits_for_the_lane_to_stay_free_not_just_the_queue_to_be_old() {
    let dir = TempDir::new("disp", "watch-idle-fresh");
    let config = Config::parse(&crate::config::testing::text("yard.db"), dir.path()).unwrap();
    let host = config.hosts.keys().next().unwrap().clone();
    let mut watched = Watched::with(config, "watch-idle-fresh");
    // Two lanes, both taken by claimed tickets; the waiter holds none.
    let filler = ticket(&watched.store, "filler", &[]).id;
    let other = ticket(&watched.store, "other", &[]).id;
    let waiter = ticket(&watched.store, "waiter", &[]).id;
    watched.tick_after(0);
    watched.store.release_claim(waiter, &holder(&host)).unwrap();
    let wait = Waiting::new(crate::store::Reason::LaneCap).on(host.clone());
    watched.store.wait_set(waiter, &wait).unwrap();
    assert_eq!(
        host_lanes(
            &watched.store,
            &watched.dispatcher.config,
            &watched.dispatcher.shared,
            &host
        )
        .unwrap()
        .taking,
        vec![filler, other]
    );
    // The host is full for 30 minutes: nothing is free, so nothing is idle.
    watched.fake.advance(Duration::from_secs(30 * 60));
    watched.dispatcher.watch_now().unwrap();
    assert_eq!(watched.open(), Vec::<String>::new());
    // The filler merges and its lane frees; the scheduler has not placed yet.
    watched.store.release_claim(filler, &holder(&host)).unwrap();
    watched.dispatcher.shared.lock().running.remove(&filler);
    watched.dispatcher.watch_now().unwrap();
    watched.fake.advance(Duration::from_secs(20));
    watched.dispatcher.watch_now().unwrap();
    assert_eq!(watched.open(), Vec::<String>::new(), "freed 20 s ago");
    assert_eq!(watched.alerts(), Vec::<String>::new());
    // Still free 10 minutes on: now the host is idle.
    watched.fake.advance(Duration::from_secs(10 * 60));
    watched.dispatcher.watch_now().unwrap();
    assert!(watched.open().contains(&format!("idle:{host}")));
}

/// A two-lane host with `filler` and `other` taking both lanes and `waiter`
/// waiting on a lane for as long as the test lets time pass.
fn idle_rig(name: &str) -> (Watched, TempDir, String, TicketId) {
    let dir = TempDir::new("disp", name);
    let config = Config::parse(&crate::config::testing::text("yard.db"), dir.path()).unwrap();
    let host = config.hosts.keys().next().unwrap().clone();
    let mut watched = Watched::with(config, name);
    let filler = ticket(&watched.store, "filler", &[]).id;
    ticket(&watched.store, "other", &[]);
    let waiter = ticket(&watched.store, "waiter", &[]).id;
    watched.tick_after(0);
    watched.store.release_claim(waiter, &holder(&host)).unwrap();
    let wait = Waiting::new(crate::store::Reason::LaneCap).on(host.clone());
    watched.store.wait_set(waiter, &wait).unwrap();
    (watched, dir, host, filler)
}

/// t-1235: a lane free for 30 minutes that a tick's launch fills and a merge
/// frees again before any watch pass starts its clock again: the tick reads
/// the host full after it launches.
#[test]
fn a_lane_that_fills_and_frees_between_two_watch_passes_starts_its_clock_again() {
    let (mut watched, _dir, host, filler) = idle_rig("watch-idle-cycle");
    let taking = |watched: &Watched| {
        let (store, dispatcher) = (&watched.store, &watched.dispatcher);
        host_lanes(store, &dispatcher.config, &dispatcher.shared, &host)
            .unwrap()
            .taking
    };
    let free_one = |watched: &mut Watched| {
        let one = taking(watched)[0];
        watched.store.release_claim(one, &holder(&host)).unwrap();
        watched.dispatcher.shared.lock().running.remove(&one);
    };
    // A claim's lease runs out over 30 minutes; the test's tickets keep theirs.
    let keep = |watched: &Watched, ids: &[TicketId]| {
        for id in ids {
            let lease = Duration::from_secs(2 * 3600);
            let _ = watched.store.claim(*id, &holder(&host), lease);
        }
    };
    // One lane frees at T0 and is read so; no watch pass runs in this test
    // until the end.
    free_one(&mut watched);
    let kept = taking(&watched);
    assert_eq!(kept.len(), 1);
    let now = watched.fake.now();
    watched.dispatcher.note_lanes(now).unwrap();
    assert!(watched.dispatcher.lanes_free_since.contains_key(&host));
    watched.fake.advance(Duration::from_secs(30 * 60));
    keep(&watched, &kept);
    // The next tick places a ticket in it: the host is full when it ends.
    watched.tick_after(0);
    assert_eq!(taking(&watched).len(), 2, "the tick filled the lane");
    assert!(
        !watched.dispatcher.lanes_free_since.contains_key(&host),
        "a full host has no free-since entry"
    );
    // A ticket waits on a lane for 30 minutes of the host being full, then a
    // merge frees a lane and the next watch pass sees it.
    let wait = Waiting::new(crate::store::Reason::LaneCap).on(host.clone());
    watched.store.wait_set(filler, &wait).unwrap();
    watched.fake.advance(Duration::from_secs(30 * 60));
    let full = taking(&watched);
    keep(&watched, &full);
    free_one(&mut watched);
    watched.fake.advance(Duration::from_secs(20));
    watched.dispatcher.watch_now().unwrap();
    assert_eq!(watched.open(), Vec::<String>::new(), "freed 20 s ago");
    watched.fake.advance(Duration::from_secs(10 * 60));
    watched.dispatcher.watch_now().unwrap();
    assert!(watched.open().contains(&format!("idle:{host}")));
}

/// t-1264: the tick's launched ticket counts as taking a lane only while its
/// pass thread runs, since the fake pass never claims it. Joining the passes
/// makes the order the slow runner sometimes gets.
#[test]
fn t1264_a_launched_ticket_counts_only_while_its_pass_runs() {
    let (mut watched, _dir, host, _filler) = idle_rig("watch-idle-t1264");
    let one = host_lanes(
        &watched.store,
        &watched.dispatcher.config,
        &watched.dispatcher.shared,
        &host,
    )
    .unwrap()
    .taking[0];
    watched.store.release_claim(one, &holder(&host)).unwrap();
    watched.dispatcher.shared.lock().running.remove(&one);
    watched.tick_after(0);
    watched.dispatcher.settle();
    let taking = host_lanes(
        &watched.store,
        &watched.dispatcher.config,
        &watched.dispatcher.shared,
        &host,
    )
    .unwrap()
    .taking;
    assert_eq!(taking.len(), 2, "the tick filled the lane");
}

/// t-1235: a host a config reload drops from `[hosts]` and a later reload
/// adds back under the same name starts its free-lane clock again, though no
/// reading of it ran while it was gone.
#[test]
fn a_host_dropped_by_a_reload_and_added_back_starts_its_clock_again() {
    let (mut watched, dir, host, filler) = idle_rig("watch-idle-readd");
    watched.store.release_claim(filler, &holder(&host)).unwrap();
    watched.dispatcher.shared.lock().running.remove(&filler);
    let now = watched.fake.now();
    watched.dispatcher.note_lanes(now).unwrap();
    assert!(watched.dispatcher.lanes_free_since.contains_key(&host));
    watched.fake.advance(Duration::from_secs(30 * 60));
    let full = watched.dispatcher.config.clone();
    let mut without = full.clone();
    without.hosts.remove(&host);
    watched.dispatcher.live.replace(without, toml::Table::new());
    watched.dispatcher.take_config().unwrap();
    assert!(!watched.dispatcher.lanes_free_since.contains_key(&host));
    watched.dispatcher.live.replace(full, toml::Table::new());
    watched.dispatcher.take_config().unwrap();
    let _ = &dir;
    watched.fake.advance(Duration::from_secs(20));
    watched.dispatcher.watch_now().unwrap();
    assert_eq!(watched.open(), Vec::<String>::new(), "back 20 s ago");
}

/// Three merges of main or repairs with no green head, in the store, reach
/// the route through a tick; a green head clears them.
#[test]
fn three_main_merges_with_no_green_head_are_alerted_as_churn() {
    let (mut watched, _dir) = Watched::new("watch-merge-churn");
    let id = ticket(&watched.store, "a", &[]).id;
    let churn = format!("churn:{id}");
    for name in ["wait_ci.merged_main", "merge.repair_started"] {
        watched.store.append_event(id, name, &json!({})).unwrap();
    }
    watched.tick_after(0);
    assert_eq!(watched.alerts(), Vec::<String>::new(), "two is not churn");
    watched
        .store
        .append_event(id, "wait_ci.merged_main_before_rerun", &json!({}))
        .unwrap();
    watched.tick_after(2);
    let alerts = watched.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].contains(&churn) && alerts[0].contains("3 times"),
        "{alerts:?}"
    );
    watched
        .store
        .append_event(id, "wait_ci.done", &json!({"commit": "abc"}))
        .unwrap();
    watched.tick_after(2);
    assert!(!watched.open().contains(&churn), "{:?}", watched.open());
}
