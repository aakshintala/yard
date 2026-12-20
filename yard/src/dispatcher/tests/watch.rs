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

/// The wait of a pass that ended at merge on `wait`, as the pass records it.
fn at_merge(watched: &Watched, id: TicketId, wait: &Wait) {
    let waiting = crate::dispatcher::wait_waiting(wait, false, None);
    watched.store.wait_set(id, &waiting).unwrap();
}

/// A green ticket with its PR open.
fn green(watched: &mut Watched) -> TicketId {
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    // A wait row is written only once the run has ticked.
    watched.tick_after(0);
    id
}

/// A watch pass `minutes` on, with no tick: the passes of a tick would
/// replace the wait rows these tests set.
fn watch_after(watched: &Watched, minutes: u64) {
    watched.fake.advance(Duration::from_secs(minutes * 60));
    watched.dispatcher.watch_now().unwrap();
}

/// t-1227: a green ticket with its PR open that waits at merge on a merge
/// hold, an overlap or a second review's approval runs no job and waits on
/// that: no stall past 12 hours. One whose merge hold was set while it still
/// waits on CI is stalled as before, as that wait is not the hold's.
#[test]
fn a_merge_held_ticket_is_not_a_stall() {
    let waits = [
        Wait::MergeHeld("held by admin: ship order".into()),
        Wait::Overlap("t-1 is ahead".into()),
        Wait::SecondReview("surveyor has not approved".into()),
    ];
    for (at, wait) in waits.iter().enumerate() {
        let (mut watched, _dir) = Watched::new(&format!("watch-held-{at}"));
        let id = green(&mut watched);
        at_merge(&watched, id, wait);
        watch_after(&watched, 12 * 60 + 1);
        assert!(!watched.open().contains(&format!("stall:{id}")), "{at}");
        assert_eq!(watched.alerts(), Vec::<String>::new(), "{at}");
    }
    let (mut watched, _dir) = Watched::new("watch-hold-at-ci");
    let id = green(&mut watched);
    watched
        .store
        .set_merge_hold(id, true, "admin", Some("ship order: behind t-1"))
        .unwrap();
    at_merge(&watched, id, &Wait::ChecksPending);
    watch_after(&watched, 46);
    assert!(watched.open().contains(&format!("stall:{id}")));
}

/// t-1227 (P-9609): a green ticket waiting only on a second review's
/// approval is no stall; after 12 hours the second-review role is reminded
/// once, the lane and the coordinator never, and an approval resolves it.
#[test]
fn a_second_review_wait_reminds_its_role_after_12_hours_only() {
    let (mut watched, _dir) = Watched::new("watch-second-review");
    let id = green(&mut watched);
    watched
        .store
        .append_event(
            id,
            "second_review.due",
            &json!({"head": "abc123", "paths": ["src/x"], "role": "surveyor"}),
        )
        .unwrap();
    at_merge(
        &watched,
        id,
        &Wait::SecondReview("surveyor's approval".into()),
    );
    let reminders = |watched: &Watched| {
        watched
            .store
            .open_cards_to(Some("surveyor"), "second-review-late ")
            .unwrap()
            .len()
    };
    watch_after(&watched, 11 * 60);
    assert_eq!(reminders(&watched), 0, "not yet 12 hours");
    watch_after(&watched, 61);
    assert_eq!(reminders(&watched), 1);
    watch_after(&watched, 60);
    assert_eq!(reminders(&watched), 1, "once per head");
    assert_eq!(watched.alerts(), Vec::<String>::new());
    assert!(!watched.open().contains(&format!("stall:{id}")));
    watched
        .store
        .resolve_second_review_of(id, "abc123", "surveyor approved")
        .unwrap();
    assert_eq!(reminders(&watched), 0, "an approval resolves it");
}

/// t-1227 (P-9492, P-9604): a green ticket held at merge, by a hold or an
/// overlap, behind a blocker raises no alert past 12 hours, while the
/// blocker, quiet as long, is stalled.
#[test]
fn a_merge_held_waiter_stays_quiet_and_its_blocker_stalls() {
    let waits = [
        Wait::MergeHeld("held by admin: ship order".into()),
        Wait::Overlap("the blocker is ahead".into()),
    ];
    for (at, wait) in waits.iter().enumerate() {
        let (mut watched, _dir) = Watched::new(&format!("watch-blocker-{at}"));
        let blocker = green(&mut watched);
        let waiter = green(&mut watched);
        at_merge(&watched, blocker, &Wait::ChecksPending);
        at_merge(&watched, waiter, wait);
        watch_after(&watched, 12 * 60 + 1);
        let open = watched.open();
        assert!(open.contains(&format!("stall:{blocker}")), "{at}: {open:?}");
        assert!(!open.contains(&format!("stall:{waiter}")), "{at}: {open:?}");
        let alerts = watched.alerts();
        assert_eq!(alerts.len(), 1, "{alerts:?}");
        assert!(
            alerts[0].contains(&format!("stall:{blocker}")),
            "{alerts:?}"
        );
    }
}

/// t-1227: a wait at merge on an overlapping ticket ahead, a merge hold or
/// a second review is a deliberate merge wait; one on CI, or at merge on
/// nothing deliberate, is not.
#[test]
fn a_merge_wait_on_an_overlap_or_a_hold_is_merge_held() {
    use crate::dispatcher::watch::merge_held;
    use crate::store::{Reason, Waiting};
    let (mut watched, _dir) = Watched::new("watch-overlap");
    let id = ticket(&watched.store, "a", &[]).id;
    // A wait row is written only once the run has ticked.
    watched.tick_after(0);
    let wait = |reason, cause: Option<&str>| {
        let mut waiting = Waiting::new(reason);
        if let Some(cause) = cause {
            waiting = waiting.cause(cause);
        }
        watched.store.wait_set(id, &waiting).unwrap();
        merge_held(watched.store.open_wait(id).unwrap().as_ref())
    };
    assert!(wait(Reason::Merge, Some(crate::dispatcher::OVERLAP)));
    assert!(wait(Reason::Merge, Some("merge_hold")));
    assert!(wait(Reason::Merge, Some("second_review")));
    assert!(!wait(Reason::Merge, None));
    assert!(!wait(Reason::Ci, None));
    assert!(!merge_held(None));
}

/// t-1227 (P-9492): a stall already open closes when the ticket's pass
/// waits on a merge hold, and the clock starts again from the hold's clear.
#[test]
fn a_merge_hold_closes_a_stall_and_its_clear_restarts_the_clock() {
    let (mut watched, _dir) = Watched::new("watch-merge-hold-clear");
    let id = green(&mut watched);
    at_merge(&watched, id, &Wait::ChecksPending);
    watch_after(&watched, 50);
    assert!(watched.open().contains(&format!("stall:{id}")));
    at_merge(
        &watched,
        id,
        &Wait::MergeHeld("held by admin: ship order".into()),
    );
    watched
        .store
        .set_merge_hold(id, true, "admin", Some("ship order: behind t-1"))
        .unwrap();
    watch_after(&watched, 2);
    assert!(!watched.open().contains(&format!("stall:{id}")));
    watch_after(&watched, 120);
    assert!(!watched.open().contains(&format!("stall:{id}")));
    watched
        .store
        .set_merge_hold(id, false, "admin", None)
        .unwrap();
    at_merge(&watched, id, &Wait::ChecksPending);
    watch_after(&watched, 30);
    assert!(
        !watched.open().contains(&format!("stall:{id}")),
        "the clock counts from the clear"
    );
    watch_after(&watched, 20);
    assert!(watched.open().contains(&format!("stall:{id}")));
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
