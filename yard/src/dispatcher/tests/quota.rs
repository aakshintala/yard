//! Quota and no-model waits, and admission with blockers and unparks.

use crate::StoreConfig;
use super::*;

/// A terminal build still needs a conductor pass to close its job row even
/// when a blocker was added after the build started.
#[test]
fn a_build_ended_after_a_blocker_is_added_must_not_stand_down() {
    let (config, _dir) = config("blocked-ended-build");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock).unwrap();
    let id = ticket(&store, "building", &[]).id;
    let blocker = ticket(&store, "blocker", &[]).id;
    store
        .claim(id, &holder(&config.service.host), Duration::from_secs(3600))
        .unwrap();
    at_build(&store, id);
    let run = store.start_run(id, &config.service.host).unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap();
    store.block(id, blocker).unwrap();
    store
        .end_job_with_form(
            id,
            Some(&job.key),
            &job.key,
            "done",
            r#"{"changed":"Build completed.","check":"Tests passed.","left_out":"","weakened":"none","state":"done"}"#,
        )
        .unwrap();
    assert_eq!(store.unfinished_jobs(id).unwrap().len(), 1);
    assert!(
        !stands_down(&store, id, false).unwrap(),
        "ended build is skipped with its job row still unfinished while its blocker is open"
    );
}

#[test]
fn raised_build_uses_normal_quota_and_host_fit() {
    use crate::types::Tier;
    struct TierFit;
    impl Lanes for TierFit {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!()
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
        fn harness_gap(
            &self,
            _: &Store,
            _: TicketId,
            _: &str,
            kind: JobKind,
            tier: Tier,
        ) -> Option<bool> {
            Some(kind == JobKind::Build && tier != Tier::Normal)
        }
    }
    let (mut config, _dir) = config("raised-build-quota");
    let mut normal = config.models.build.0.normal[0].clone();
    normal.provider = Some("normal-provider".to_string());
    let mut deep = normal.clone();
    deep.provider = Some("deep-provider".to_string());
    config.models.build.0.normal = vec![normal];
    config.models.build.0.deep = vec![deep];
    let host = config.service.host.clone();
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "raised", &[]).id;
    at_build(&store, id);
    store
        .append_event(
            id,
            "tier.raised",
            &json!({"to": "deep", "paths": ["src/test.rs"]}),
        )
        .unwrap();
    store
        .quota_depleted("normal-provider", Timestamp(3_601_000))
        .unwrap();
    let dispatcher = Dispatcher::new(
        config.clone(),
        clock,
        Arc::new(TierFit),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    let ticket = store.ticket(id).unwrap();
    let tiers = dispatcher.tiers(&ticket).unwrap();
    assert_eq!(
        dispatcher.fit_of(&mut Default::default(), &ticket, tiers, &host),
        Fit::Fits
    );
    let view = store.quota_view(&config.quota).unwrap();
    let wait = dispatcher
        .out_of_quota(&view, &ticket, &store.events(id).unwrap(), &host)
        .unwrap()
        .unwrap();
    assert_eq!(wait.0, JobKind::Build);
    assert!(
        wait.1
            .iter()
            .any(|reason| reason.contains("normal-provider")),
        "{:?}",
        wait.1
    );
}

/// models.md M2: twenty ready tickets and no build entry with quota give
/// one alert to flywheel, and no pass runs.
#[test]
fn twenty_ready_tickets_and_no_passing_build_entry_give_one_alert_and_no_pass() {
    let (config, _dir) = config("quota-twenty");
    let config = one_build_entry(config, 20);
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let ids: Vec<TicketId> = (0..20)
        .map(|n| ticket(&store, &format!("t{n}"), &[]).id)
        .collect();
    for id in &ids {
        at_build(&store, *id);
    }
    store
        .quota_depleted("p-build", Timestamp(1_000 + 3 * 60 * 60_000))
        .unwrap();
    let shared = Arc::new(Shared::new(20));
    let mut dispatcher = Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), []);
    let open = store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].name, "quota:build");
    assert_eq!(open[0].role, "flywheel");
    assert_eq!(open[0].tickets, ids);
    for minutes in [10, 20, 30, 40] {
        fake.step(Timestamp(1_000 + minutes * 60_000));
        assert_eq!(dispatcher.tick().unwrap(), []);
    }

    let posts = quota_posts(&store);
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(posts[0].addressee, "flywheel");
    assert_eq!(posts[0].kind, crate::store::PostKind::Alert);
    let body = &posts[0].body;
    assert!(body.contains("20 tickets wait"), "{body}");
    assert!(body.contains("p-build depleted until"), "{body}");
    for id in &ids {
        assert!(
            store
                .events(*id)
                .unwrap()
                .iter()
                .all(|e| e.name != "parked")
        );
        assert!(store.jobs(*id).unwrap().is_empty());
    }
}

/// F-1241, F-1242: an entry the ticket's `not-harness` mark passes over
/// does not count as one that may run: with it and a depleted entry
/// the list has none, and twenty ready tickets so marked wait under one
/// condition with no pass run.
#[test]
fn a_marked_off_entry_with_a_depleted_one_leaves_no_entry_and_no_pass_runs() {
    let (mut config, _dir) = config("quota-marked");
    let entry = |model: &str, provider: &str, harness: Option<&str>| crate::config::Model {
        model: model.to_string(),
        effort: None,
        family: "family-a".to_string(),
        provider: Some(provider.to_string()),
        quota_key: None,
        display: None,
        harness: harness.map(str::to_string),
        equal: false,
    };
    let list = vec![
        entry("model-a", "p-free", None),
        entry("fiber/model-b", "p-out", None),
    ];
    config.models.build = crate::config::Step(crate::config::Tiers {
        small: list.clone(),
        normal: list.clone(),
        deep: list,
    });
    let host = config.service.host.clone();
    config.hosts.get_mut(&host).unwrap().lanes = 20;
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let ids: Vec<TicketId> = (0..20)
        .map(|n| ticket(&store, &format!("t{n}"), &[]).id)
        .collect();
    for id in &ids {
        at_build(&store, *id);
        store
            .set_not_harness(*id, "claude", false, "surveyor")
            .unwrap();
    }
    store
        .quota_depleted("p-out", Timestamp(1_000 + 3 * 60 * 60_000))
        .unwrap();
    let shared = Arc::new(Shared::new(20));
    let mut dispatcher = Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), []);

    let open = store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].name, "quota:build");
    assert_eq!(open[0].tickets, ids);
    assert!(
        open[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("p-out depleted")
    );
    for id in &ids {
        assert!(store.jobs(*id).unwrap().is_empty());
    }
    // With the mark gone from one ticket its free entry runs, so the
    // ticket is no longer kept from launching.
    store
        .set_not_harness(ids[0], "claude", true, "surveyor")
        .unwrap();
    let launched = dispatcher.tick().unwrap();
    dispatcher.settle();
    assert_eq!(launched, [ids[0]]);
}

/// Lanes whose host refuses the harness of the entry on `p-free` and so
/// picks none: what the pick says of each entry is `skipped`.
struct HostRefuses;

impl Lanes for HostRefuses {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        panic!("no pass may run")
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

    fn pick(
        &self,
        _: &Store,
        _: TicketId,
        _: &str,
        _: crate::ports::job_runner::JobKind,
        _: crate::types::Tier,
        quota: &crate::ports::job_runner::QuotaView,
    ) -> Option<crate::ports::job_runner::Pick> {
        let out = quota.held["p-out"].clone();
        Some(crate::ports::job_runner::Pick {
            paces: Vec::new(),
            chosen: None,
            skipped: vec![
                (
                    "free".to_string(),
                    "this host refuses harness claude".to_string(),
                ),
                ("out".to_string(), out),
            ],
            list: Vec::new(),
            marked: Vec::new(),
            harness_gap: false,
        })
    }
}

/// F-1241: the host's own refusals count too: an entry on a provider
/// with room that the ticket's host refuses the harness of leaves the
/// ticket with no entry, and it waits on quota with no pass run.
#[test]
fn an_entry_the_host_refuses_does_not_count_as_one_that_may_run() {
    let (mut config, _dir) = config("quota-host-refuses");
    let entry = |model: &str, provider: &str| crate::config::Model {
        model: model.to_string(),
        effort: None,
        family: "family-a".to_string(),
        provider: Some(provider.to_string()),
        quota_key: None,
        display: None,
        harness: None,
        equal: false,
    };
    let list = vec![entry("free", "p-free"), entry("out", "p-out")];
    config.models.build = crate::config::Step(crate::config::Tiers {
        small: list.clone(),
        normal: list.clone(),
        deep: list,
    });
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "refused", &[]).id;
    at_build(&store, id);
    store
        .quota_depleted("p-out", Timestamp(1_000 + 3 * 60 * 60_000))
        .unwrap();
    let shared = Arc::new(Shared::new(4));
    let mut dispatcher = Dispatcher::new(config, clock, Arc::new(HostRefuses), shared).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), []);

    let open = store.open_conditions().unwrap();
    assert_eq!(open[0].name, "quota:build");
    assert_eq!(open[0].tickets, [id]);
}

/// F-1211: the condition names the providers of every holder: ready
/// tickets kept from launching, written by the dispatcher, do not
/// replace the reasons a pass left for a ticket in flight.
#[test]
fn keeping_quota_names_the_reasons_of_in_flight_and_ready_holders_together() {
    let (config, _dir) = config("quota-reasons");
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let flying = ticket(&store, "flies", &[]).id;
    let ready = ticket(&store, "ready", &[]).id;
    let later = Timestamp(10_000_000);
    store.quota_depleted("p-x", later).unwrap();
    store.quota_depleted("p-y", later).unwrap();
    let out = store.quota_view(&config.quota).unwrap().held;
    store
        .quota_keep("quota:build", &[(flying, vec![out["p-x"].clone()])], |_| {
            true
        })
        .unwrap();
    let dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(4))).unwrap();
    let skipped = BTreeMap::from([("build".to_string(), vec![(ready, vec![out["p-y"].clone()])])]);

    dispatcher
        .keep_quota(&skipped, &BTreeSet::from([flying]))
        .unwrap();

    let open = store.open_conditions().unwrap();
    assert_eq!(open[0].tickets, [flying, ready]);
    let detail = open[0].detail.as_deref().unwrap();
    assert!(detail.contains("p-x depleted"), "{detail}");
    assert!(detail.contains("p-y depleted"), "{detail}");
}

/// models.md M2: with one entry, twenty tickets out of quota give one
/// alert and no park, and run again once the backoff has passed; the
/// condition closes with a note.
#[test]
fn with_one_entry_twenty_tickets_wait_without_parking_and_run_after_the_backoff() {
    let (config, _dir) = config("quota-backoff");
    let config = one_build_entry(config, 20);
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let ids: Vec<TicketId> = (0..20)
        .map(|n| ticket(&store, &format!("t{n}"), &[]).id)
        .collect();
    for id in &ids {
        at_build(&store, *id);
    }
    let backoff = u64::from(config.quota.backoff_minutes) * 60;
    let reset = Timestamp(1_000).plus(Duration::from_secs(backoff + 15 * 60));
    store.quota_depleted("p-build", reset).unwrap();
    let shared = Arc::new(Shared::new(20));
    let mut dispatcher = Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), []);
    fake.advance(Duration::from_secs(backoff));
    assert_eq!(dispatcher.tick().unwrap(), []);
    assert_eq!(quota_posts(&store).len(), 1);
    for id in &ids {
        assert!(
            store
                .events(*id)
                .unwrap()
                .iter()
                .all(|e| e.name != "parked")
        );
    }

    fake.step(reset);
    let launched = dispatcher.tick().unwrap();
    dispatcher.settle();
    assert_eq!(launched, ids);
    assert!(store.open_conditions().unwrap().is_empty());
    let posts = quota_posts(&store);
    assert_eq!(posts.len(), 2, "{posts:?}");
    assert!(crate::store::resolves(&posts[1]), "{posts:?}");
    assert_eq!(posts[1].reply_to, Some(posts[0].id));
    assert!(!store.topic(posts[0].id).unwrap().open);
}

/// models.md section 4 (F-1207): a ticket whose pass left it waiting on
/// `quota:<step>` takes no lane while it waits, so on a one-lane host
/// another ticket whose models have quota runs; when the quota is back
/// it takes a lane through admission again.
#[test]
fn a_ticket_waiting_on_quota_holds_no_lane_against_the_cap() {
    let (config, _dir) = config("quota-lane");
    let config = one_build_entry(config, 1);
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let waiting = ticket(&store, "waits", &[]).id;
    let other = ticket(&store, "runs", &[]).id;
    at_build(&store, waiting);
    let me = holder(&config.service.host);
    store
        .claim(waiting, &me, Duration::from_secs(3600))
        .unwrap();
    store.condition_hold("quota:review", waiting).unwrap();
    let shared = Arc::new(Shared::new(1));
    // The pass that left it waiting has backed off, as a wait does.
    let later = clock.monotonic() + Duration::from_secs(600);
    shared.lock().not_before.insert(waiting, later);
    let mut dispatcher = Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();

    let held = store.held_by(&me).unwrap();
    assert_eq!(held, [waiting]);
    assert!(!takes_lane(&store, waiting).unwrap());
    let launched = dispatcher.tick().unwrap();
    dispatcher.settle();

    assert_eq!(launched, [other]);
}

/// models.md M6: a ticket whose pass waited `no_model` holds no lane,
/// so on a one-lane host another ticket runs beside it.
#[test]
fn a_ticket_waiting_on_no_model_holds_no_lane_against_the_cap() {
    let (config, _dir) = config("no-model-lane");
    let config = one_build_entry(config, 1);
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let waiting = ticket(&store, "waits", &[]).id;
    let other = ticket(&store, "runs", &[]).id;
    at_build(&store, waiting);
    let me = holder(&config.service.host);
    store
        .claim(waiting, &me, Duration::from_secs(3600))
        .unwrap();
    // A fresh `Shared`, as after a restart of yardd: the wait is the
    // stored row alone.
    let shared = Arc::new(Shared::new(1));
    let later = clock.monotonic() + Duration::from_secs(600);
    shared.lock().not_before.insert(waiting, later);
    let mut dispatcher = Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();
    store.yardd_ticked().unwrap();
    let row = Waiting::new(Reason::NoModel)
        .on(&config.service.host)
        .detail("p-build (refused)")
        .holding(false);
    assert!(store.wait_set(waiting, &row).unwrap());
    // The status and the console count lanes the same way admission does.
    let used = lanes_in_use(&store, &[waiting], &BTreeSet::new(), &BTreeSet::new(), None).unwrap();
    assert!(used.taking.is_empty(), "{used:?}");
    assert_eq!(used.held_parked, [waiting]);

    let launched = dispatcher.tick().unwrap();
    dispatcher.settle();

    assert_eq!(launched, [other]);
}

/// models.md M6 (F-2284): a `no_model` wait whose retry time has come
/// while another ticket fills the lane cap is refused by admission, and
/// the refusal's row keeps the lane given up: the next tick still
/// refuses it, and it never runs over the cap.
#[test]
fn a_no_model_wait_refused_for_the_cap_stays_without_a_lane() {
    let (config, _dir) = config("no-model-refused");
    let config = one_build_entry(config, 1);
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let waiting = ticket(&store, "waits", &[]).id;
    let full = ticket(&store, "full", &[]).id;
    let me = holder(&config.service.host);
    for id in [waiting, full] {
        at_build(&store, id);
        store.claim(id, &me, Duration::from_secs(3600)).unwrap();
    }
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher = Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();
    store.yardd_ticked().unwrap();
    // Its pass ended in `no_model`, and its retry time is past.
    let row = Waiting::new(Reason::NoModel)
        .on(&config.service.host)
        .detail("p-build (refused)")
        .holding(false);
    assert!(store.wait_set(waiting, &row).unwrap());
    assert!(!takes_lane(&store, waiting).unwrap());
    assert!(takes_lane(&store, full).unwrap());

    for _ in 0..2 {
        let launched = dispatcher.tick().unwrap();
        dispatcher.settle();
        assert!(!launched.contains(&waiting), "{launched:?}");
        let open = store.open_wait(waiting).unwrap().unwrap();
        assert_ne!(open.reason, Reason::NoModel.name());
        assert!(!open.holds_lane, "{open:?}");
        assert!(!takes_lane(&store, waiting).unwrap());
    }
}

/// models.md section 4 (F-1214): the check on a ready ticket is for its
/// first job. With the build's provider out and the questions' not, the
/// ticket runs its questions, and no `quota:build` opens.
#[test]
fn a_ready_ticket_whose_questions_have_quota_runs_though_its_build_has_none() {
    let (config, _dir) = config("quota-first");
    let config = one_build_entry(config, 4);
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    store
        .quota_depleted("p-build", Timestamp(1_000 + 3 * 60 * 60_000))
        .unwrap();
    let shared = Arc::new(Shared::new(4));
    let mut dispatcher = Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), [id]);
    dispatcher.settle();
    assert!(store.open_conditions().unwrap().is_empty());
}

/// models.md section 4 (F-1216): the dispatcher keeps a holder whose
/// pass is at work though this tick's snapshot of the held tickets did
/// not have it, and drops one with no pass and no claim.
#[test]
fn keeping_quota_does_not_drop_a_holder_a_pass_added_after_the_snapshot() {
    let (config, _dir) = config("quota-keep");
    let config = one_build_entry(config, 4);
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let running = ticket(&store, "running", &[]).id;
    let gone = ticket(&store, "gone", &[]).id;
    store.condition_hold("quota:build", running).unwrap();
    store.condition_hold("quota:build", gone).unwrap();
    let shared = Arc::new(Shared::new(4));
    shared.lock().running.insert(running);
    let dispatcher = Dispatcher::new(config, clock, Arc::new(Failing), shared).unwrap();

    dispatcher
        .keep_quota(&BTreeMap::new(), &BTreeSet::new())
        .unwrap();

    let open = store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].tickets, [running]);
}

/// Every pass is noted, then ends in an error before the conductor.
pub(super) struct Noting(pub(super) Mutex<Vec<TicketId>>);

impl Lanes for Noting {
    fn pass(&self, id: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        self.0.lock().unwrap().push(id);
        Err(ConductorError::Port(PortError::Failed {
            port: "git",
            message: "cannot lock ref".to_string(),
        }))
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

/// A store error on a later candidate ends the scan, not the start of the
/// tickets already admitted: each holds a running mark only its pass
/// clears, so one left unstarted would hold its lane until a restart.
#[test]
fn a_store_error_midway_through_admission_still_starts_the_tickets_let_in() {
    let (config, _dir) = config("admit-then-error");
    let config = one_build_entry(config, 4);
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let first = ticket(&store, "first", &[]).id;
    let second = ticket(&store, "second", &[]).id;
    // The second held `quota:<step>` while it was skipped: its release
    // fails, as a busy database does.
    store.condition_hold("quota:review", second).unwrap();
    rusqlite::Connection::open(&config.database)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_release BEFORE DELETE ON condition_holders
                 BEGIN SELECT RAISE(ABORT, 'database is busy'); END;",
        )
        .unwrap();
    let lanes = Arc::new(Noting(Mutex::new(Vec::new())));
    let shared = Arc::new(Shared::new(4));
    let mut dispatcher =
        Dispatcher::new(config.clone(), clock, lanes.clone(), shared.clone()).unwrap();

    assert!(dispatcher.tick().is_err());
    dispatcher.settle();

    let mut passes = lanes.0.lock().unwrap().clone();
    passes.sort();
    assert_eq!(passes, [first, second]);
    assert!(shared.lock().running.is_empty());
}

/// Every pass ends in a `NoModel` wait for the same reason.
struct NoEntry(&'static str);

impl Lanes for NoEntry {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        Ok(Report {
            outcome: Outcome::Wait {
                step: Step::Review,
                on: Wait::NoModel(self.0.to_string()),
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
}

/// The dispatcher's own pass keeps a successful `NoModel` report: it
/// notes the reason it told the operator, and retries after the wait.
#[test]
fn a_pass_that_waits_on_no_model_is_told_to_the_operator_and_retried_later() {
    let (config, _dir) = config("no-model-pass");
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let shared = Shared::new(1);
    shared.lock().running.insert(id);

    let lanes = NoEntry("a-2 (family a wrote the change)");
    let result = pass(&lanes, &shared, &clock, &config, id).unwrap();
    assert!(matches!(
        result.outcome,
        Outcome::Wait {
            step: Step::Review,
            on: Wait::NoModel(_)
        }
    ));
    let state = shared.lock();
    assert_eq!(
        state.no_model.get(&id).map(String::as_str),
        Some("a-2 (family a wrote the change)")
    );
    assert!(state.not_before.contains_key(&id));
    assert!(!state.running.contains(&id));
}

#[test]
fn a_no_model_wait_is_told_once_naming_the_step_and_that_no_entry_is_usable() {
    let wait = |why: &str| {
        Ok(Report {
            outcome: Outcome::Wait {
                step: Step::Review,
                on: Wait::NoModel(why.to_string()),
            },
            alerts: Vec::new(),
        })
    };
    let id = TicketId(7);
    let mut told = HashMap::new();
    let first = no_model_notice(&mut told, id, &wait("a-1 (family a wrote the change)"));
    let first = first.unwrap();
    assert!(first.contains(&id.to_string()), "{first}");
    assert!(first.contains(&Step::Review.to_string()), "{first}");
    assert!(first.contains("no model entry is usable"), "{first}");
    assert!(first.contains("a-1 (family a wrote the change)"), "{first}");
    // The same reason on the next pass is not told again; a new one is.
    assert_eq!(
        no_model_notice(&mut told, id, &wait("a-1 (family a wrote the change)")),
        None
    );
    assert!(no_model_notice(&mut told, id, &wait("b-1 (depleted)")).is_some());
    // A pass that ends otherwise clears it, so the next wait is told.
    let done = Ok(Report {
        outcome: Outcome::Done,
        alerts: Vec::new(),
    });
    assert_eq!(no_model_notice(&mut told, id, &done), None);
    assert!(no_model_notice(&mut told, id, &wait("b-1 (depleted)")).is_some());
}

/// An open PR must still be admitted to inspect CI when a blocker is open.
#[test]
fn open_pr_can_inspect_ci_with_an_open_blocker() {
    let (config, _dir) = config("blocked-open-pr-ci");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock).unwrap();
    let id = ticket(&store, "PR", &[]).id;
    let blocker = ticket(&store, "blocker", &[]).id;
    store
        .claim(id, &holder(&config.service.host), Duration::from_secs(3600))
        .unwrap();
    store
        .append_event(id, "push.done", &json!({"commit": "abc"}))
        .unwrap();
    store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    store.block(id, blocker).unwrap();
    let shared = Arc::new(Shared::new(1));
    let result = admit(
        &store,
        &config,
        &Failing,
        &shared,
        id,
        None,
        &mut Default::default(),
    )
    .unwrap();
    assert!(result.is_ok(), "open PR cannot inspect CI: {result:?}");
}

/// A pushed ticket can recover its claim after the blocker was added.
#[test]
fn a_pushed_ticket_with_a_blocker_can_be_claimed_again() {
    let (config, _dir) = config("blocked-pushed");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock).unwrap();
    let id = ticket(&store, "pushed", &[]).id;
    let blocker = ticket(&store, "blocker", &[]).id;
    store
        .append_event(id, "push.done", &json!({"commit": "abc"}))
        .unwrap();
    store.block(id, blocker).unwrap();
    assert!(
        store
            .ready_list()
            .unwrap()
            .iter()
            .any(|ticket| ticket.id == id)
    );
    assert!(
        store
            .claim(id, &holder(&config.service.host), Duration::from_secs(3600))
            .is_ok()
    );
}

/// A claim and saved work without a pushed head cannot pass a blocker.
#[test]
fn a_blocked_ticket_with_a_lapsed_claim_and_saved_work_cannot_recover() {
    let (config, _dir) = config("blocked-lapsed");
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock).unwrap();
    let id = ticket(&store, "started", &[]).id;
    let blocker = ticket(&store, "blocker", &[]).id;
    store
        .claim(id, &holder(&config.service.host), Duration::from_secs(1))
        .unwrap();
    store.block(id, blocker).unwrap();
    let shared = Arc::new(Shared::new(1));
    for saved in [false, true] {
        if saved {
            fake.step(Timestamp(3_000));
            assert!(
                !store
                    .ready_list()
                    .unwrap()
                    .iter()
                    .any(|ticket| ticket.id == id)
            );
            store
                .append_event(id, "wip.saved", &json!({"saved": "branch"}))
                .unwrap();
        }
        let result = admit(
            &store,
            &config,
            &Failing,
            &shared,
            id,
            None,
            &mut Default::default(),
        )
        .unwrap();
        assert!(
            result
                .as_ref()
                .is_err_and(|reason| reason.contains("blocked")),
            "{result:?}"
        );
    }
    assert!(
        !store
            .ready_list()
            .unwrap()
            .iter()
            .any(|ticket| ticket.id == id)
    );
    assert!(
        store
            .claim(id, &holder(&config.service.host), Duration::from_secs(60))
            .is_err()
    );
}

/// An unparked ticket with a pushed head continues despite a blocker; a close
/// request also runs past its blocker.
#[test]
fn a_held_unparked_ticket_continues_with_an_open_blocker() {
    let (config, _dir) = config("held-blocked");
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let held = ticket(&store, "held", &[]).id;
    let blocker = ticket(&store, "blocker", &[]).id;
    let closing = ticket(&store, "closing", &[blocker]).id;
    store
        .claim(
            held,
            &holder(&config.service.host),
            Duration::from_secs(3600),
        )
        .unwrap();
    store
        .append_event(held, "push.done", &json!({"commit": "abc"}))
        .unwrap();
    let park = json!({"reason": "nothing_built", "step": "build", "seen": "", "logs": []});
    store.append_event(held, "parked", &park).unwrap();
    store.block(held, blocker).unwrap();
    store
        .append_event(held, UNPARKED, &json!({ "by": "yard unpark" }))
        .unwrap();
    let close = json!({"reason": "duplicate", "by": "flywheel"});
    store
        .append_event(closing, "close.requested", &close)
        .unwrap();
    let wait = Duration::from_secs(config.service.wait_secs);
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher = Dispatcher::new(
        config.clone(),
        clock,
        Arc::new(Limited(wait)),
        shared.clone(),
    )
    .unwrap();

    assert_eq!(dispatcher.tick().unwrap(), [held, blocker, closing]);
    dispatcher.settle();
}

/// A close whose save parked and was unparked is over: admission treats
/// the ticket as ordinary work again, so it waits behind its open
/// blocker and for a free lane. While the close was in force it did
/// neither.
#[test]
fn an_unparked_failed_close_is_ordinary_work_to_admission() {
    let (config, _dir) = config("failed-close-unparked");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock).unwrap();
    let blocker = ticket(&store, "blocker", &[]).id;
    let blocked = ticket(&store, "blocked", &[blocker]).id;
    let full = ticket(&store, "full", &[]).id;
    let shared = Arc::new(Shared::new(1));
    // Every lane of the host is held by tickets other than these.
    let lanes = caps(&store, &config, &shared, &config.service.host)
        .unwrap()
        .lanes;
    for n in 0..lanes {
        let filler = ticket(&store, &format!("filler {n}"), &[]).id;
        store
            .claim(
                filler,
                &holder(&config.service.host),
                Duration::from_secs(3600),
            )
            .unwrap();
    }
    let admit = |id| {
        admit(
            &store,
            &config,
            &Failing,
            &shared,
            id,
            None,
            &mut Default::default(),
        )
        .unwrap()
    };
    let close = json!({"reason": "duplicate", "by": "flywheel"});
    for id in [blocked, full] {
        store.append_event(id, "close.requested", &close).unwrap();
        // The close is in force: it runs past a blocker and a full host.
        assert!(admit(id).is_ok(), "{id}");
        // An admitted ticket counts as running; its pass is not run here.
        shared.lock().running.remove(&id);
        shared.lock().on_host.remove(&id);
    }
    for id in [blocked, full] {
        let park = json!({"reason": "job_failed", "step": "after_merge", "seen": "", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        store
            .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
            .unwrap();
    }
    assert_eq!(
        admit(blocked),
        Err(format!(
            "{blocked} is blocked by {blocker}: it runs once they close"
        ))
    );
    assert_eq!(
        admit(full),
        Err(format!(
            "all {lanes} lanes on {} are taken",
            config.service.host
        ))
    );
    // A later request is a close in force again.
    for id in [blocked, full] {
        store.append_event(id, "close.requested", &close).unwrap();
        assert!(admit(id).is_ok(), "{id}");
        // An admitted ticket counts as running; its pass is not run here.
        shared.lock().running.remove(&id);
        shared.lock().on_host.remove(&id);
    }
}

/// A close requested before another pass's park is still in force: the park
/// does not refuse it (t-895). The close's own park, at `after_merge`, and
/// the owner's Stop do.
#[test]
fn a_park_after_a_close_request_admits_the_close_unless_the_close_or_owner_parked() {
    let (config, _dir) = config("close-past-a-park");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock).unwrap();
    let shared = Arc::new(Shared::new(1));
    let close = json!({"reason": "abandon", "by": "owner"});
    let parks = [
        (
            json!({"reason": "merge_conflict", "step": "check", "seen": "", "logs": []}),
            true,
        ),
        (
            json!({"reason": "job_failed", "step": "after_merge", "seen": "", "logs": []}),
            false,
        ),
        (
            json!({"reason": "stopped", "step": "check", "seen": "", "logs": []}),
            false,
        ),
    ];
    for (park, admitted) in parks {
        let id = ticket(&store, &format!("{park}"), &[]).id;
        store.append_event(id, "close.requested", &close).unwrap();
        store.append_event(id, "parked", &park).unwrap();
        assert_eq!(store.close_requested().unwrap().contains(&id), admitted);
        let let_in = admit(
            &store,
            &config,
            &Failing,
            &shared,
            id,
            None,
            &mut Default::default(),
        );
        assert_eq!(let_in.unwrap().is_ok(), admitted, "{park}");
        shared.lock().running.remove(&id);
        shared.lock().on_host.remove(&id);
    }
}

/// A close whose save parked for a workflow change and was then released
/// takes its pass with every lane of the host taken: the close stands
/// (parks.md 3b), so it starts no lane wait (t-2200).
#[test]
fn a_released_workflow_close_is_admitted_with_every_lane_taken() {
    let (config, _dir) = config("released-workflow-close");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock).unwrap();
    let id = ticket(&store, "released close", &[]).id;
    let shared = Arc::new(Shared::new(1));
    let lanes = caps(&store, &config, &shared, &config.service.host)
        .unwrap()
        .lanes;
    for n in 0..lanes {
        let filler = ticket(&store, &format!("filler {n}"), &[]).id;
        store
            .claim(
                filler,
                &holder(&config.service.host),
                Duration::from_secs(3600),
            )
            .unwrap();
        shared.lock().running.insert(filler);
        shared
            .lock()
            .on_host
            .insert(filler, config.service.host.clone());
    }
    let close = json!({"reason": "abandon", "by": "owner"});
    store.append_event(id, "close.requested", &close).unwrap();
    let park = json!({"reason": "workflow_edit", "step": "after_merge", "seen": "", "logs": []});
    store.append_event(id, "parked", &park).unwrap();
    store
        .append_event(id, UNPARKED, &json!({ "by": "owner" }))
        .unwrap();
    let verdict = admit(
        &store,
        &config,
        &Failing,
        &shared,
        id,
        None,
        &mut Default::default(),
    )
    .unwrap();
    assert!(verdict.is_ok(), "{verdict:?}");
}
