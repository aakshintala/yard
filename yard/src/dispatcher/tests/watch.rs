//! The watch through a tick (pipeline.md, "The watch"; D-1148-1): what no
//! event triggers reaches the role `[alerts]` routes it to, once, and a
//! quiet watch writes nothing.

use std::time::Duration;

use serde_json::json;

use super::*;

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
        let dispatcher = Dispatcher::new(
            config.clone(),
            clock.clone(),
            Arc::new(WaitingOnPass),
            shared,
        )
        .unwrap();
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

/// The ticket's host: 6 lanes, 5 taken, job cap 4, `jobs` jobs in use, and a
/// ticket waiting 11 minutes on lane_cap. Returns the open `idle:` detail.
fn idle_detail(name: &str, jobs: usize) -> Option<String> {
    idle_detail_at(name, jobs, false, false)
}

/// [`idle_detail`] with the build slot (cap 1) taken or not, for a ticket
/// whose next step is the check (`check`) or a build job.
fn idle_detail_at(name: &str, jobs: usize, check: bool, build_taken: bool) -> Option<String> {
    let dir = TempDir::new("disp", name);
    let mut config = Config::parse(&crate::config::testing::text("yard.db"), dir.path()).unwrap();
    let a = config.hosts.keys().next().unwrap().clone();
    config.hosts.get_mut(&a).unwrap().lanes = 6;
    let mut watched = Watched::with(config, name);
    let waiting = ticket(&watched.store, "a", &[]).id;
    watched.tick_after(0);
    if check {
        let built = crate::conductor::Event::Built {
            job: crate::types::JobId(1),
            commit: crate::types::CommitSha("c1".to_string()),
            node: None,
        };
        let claimed = crate::conductor::Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: crate::ports::git::Worktree {
                path: "worktrees/t-1".into(),
                branch: "yard/t-1".to_string(),
            },
        };
        let (name, payload) = claimed.to_row().unwrap();
        watched
            .store
            .append_event(waiting, &name, &payload)
            .unwrap();
        let asked = crate::conductor::Event::QuestionsAsked {
            job: crate::types::JobId(9),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        };
        let (name, payload) = asked.to_row().unwrap();
        watched
            .store
            .append_event(waiting, &name, &payload)
            .unwrap();
        let (name, payload) = built.to_row().unwrap();
        watched
            .store
            .append_event(waiting, &name, &payload)
            .unwrap();
    }
    // The tick already claimed the waiting ticket: four more make five taken.
    for _ in 0..4 {
        let id = ticket(&watched.store, "held", &[]).id;
        watched
            .store
            .claim(id, &holder(&a), Duration::from_secs(3600))
            .unwrap();
    }
    watched.store.set_job_cap(&a, 4).unwrap();
    for n in 0..jobs {
        let ask = crate::service::gate::JobAsk {
            ticket: None,
            repo: "other".to_string(),
            fix: false,
        };
        watched
            .dispatcher
            .shared
            .slots(&a)
            .reserve_job(&format!("held-{n}"), None, ask);
    }
    let slots = watched.dispatcher.shared.slots(&a);
    slots.set_cap(1);
    if build_taken {
        slots.reserve("build-held", None);
    }
    let wait = Waiting::new(crate::store::Reason::LaneCap).on(a.clone());
    watched.store.wait_set(waiting, &wait).unwrap();
    watched.fake.advance(Duration::from_secs(11 * 60));
    watched.dispatcher.watch_now().unwrap();
    watched
        .store
        .open_conditions()
        .unwrap()
        .into_iter()
        .find(|open| open.name == format!("idle:{a}"))
        .map(|open| open.detail.unwrap_or_default())
}

/// t-1251: a host with a lane free but every job slot taken (or over the
/// cap) cannot take the waiting ticket, so it is not idle.
#[test]
fn idle_does_not_count_a_lane_when_the_job_cap_is_full() {
    assert_eq!(idle_detail("watch-idle-jobs-full", 4), None);
    assert_eq!(idle_detail("watch-idle-jobs-over", 5), None);
}

/// t-1251: with one job slot free the host is idle, and the alert counts
/// the free job slots, not the free lanes.
#[test]
fn idle_counts_a_lane_while_a_job_slot_is_free() {
    let detail = idle_detail("watch-idle-jobs-free", 3).expect("idle");
    assert!(detail.starts_with("1 lanes free"), "{detail}");
}

/// D-1251-1: 3 of 4 job slots free and a lane free, but the one build slot is
/// taken: a ticket whose next step is the check cannot start, so no idle alert;
/// the same state with the build slot free, or with a build job next, is idle.
#[test]
fn idle_needs_a_build_slot_only_for_a_step_that_runs_in_one() {
    assert_eq!(idle_detail_at("watch-idle-check-full", 1, true, true), None);
    assert!(idle_detail_at("watch-idle-check-free", 1, true, false).is_some());
    assert!(idle_detail_at("watch-idle-build-full", 1, false, true).is_some());
}

/// t-1251: lanes free beyond the free job slots are not counted.
#[test]
fn idle_counts_free_job_slots_when_fewer_than_free_lanes() {
    let dir = TempDir::new("disp", "watch-idle-min");
    let mut config = Config::parse(&crate::config::testing::text("yard.db"), dir.path()).unwrap();
    let a = config.hosts.keys().next().unwrap().clone();
    config.hosts.get_mut(&a).unwrap().lanes = 6;
    let mut watched = Watched::with(config, "watch-idle-min");
    let waiting = ticket(&watched.store, "a", &[]).id;
    watched.tick_after(0);
    watched.store.set_job_cap(&a, 4).unwrap();
    let ask = crate::service::gate::JobAsk {
        ticket: None,
        repo: "other".to_string(),
        fix: false,
    };
    watched
        .dispatcher
        .shared
        .slots(&a)
        .reserve_job("held", None, ask);
    let wait = Waiting::new(crate::store::Reason::LaneCap).on(a.clone());
    watched.store.wait_set(waiting, &wait).unwrap();
    watched.fake.advance(Duration::from_secs(11 * 60));
    watched.dispatcher.watch_now().unwrap();
    let open = watched.store.open_conditions().unwrap();
    let detail = open
        .iter()
        .find(|open| open.name == format!("idle:{a}"))
        .and_then(|open| open.detail.clone())
        .expect("idle");
    // 6 lanes free, 3 job slots free.
    assert!(detail.starts_with("3 lanes free"), "{detail}");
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
