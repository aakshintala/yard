//! Harness waits on a host mark, and whether a host fits a ticket's steps.

use super::*;

#[test]
fn live_picks_share_policy_until_a_set_changes_the_config() {
    let (config, _dir, _) = two_hosts("live-pick-policy");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock).unwrap();
    let tickets: Vec<_> = ["a", "b", "c"]
        .into_iter()
        .map(|name| ticket(&store, name, &[]))
        .collect();
    let live = crate::service::LiveLanes {
        config: config.clone().into(),
        yard: PathBuf::from("yard"),
        workers: Default::default(),
        tokens: Default::default(),
        lane_tokens: Default::default(),
    };
    let before = crate::cli::runner_builds();
    for ticket in &tickets {
        for host in [config.service.host.as_str(), "fit-host"] {
            assert!(
                live.fit_pick(
                    &store,
                    ticket.id,
                    host,
                    JobKind::Build,
                    crate::types::Tier::Normal,
                    &Default::default()
                )
                .is_some()
            );
            // Quota/admission picks may route through the review worker;
            // they must share the same host-independent policy as fit picks.
            assert!(
                live.pick(
                    &store,
                    ticket.id,
                    host,
                    JobKind::Build,
                    crate::types::Tier::Normal,
                    &Default::default()
                )
                .is_some()
            );
        }
    }
    assert_eq!(crate::cli::runner_builds() - before, 1);
    crate::settings::set(
        &config,
        &store,
        "jobs.job_timeout_secs",
        Some("7200"),
        "flywheel",
        "slow builds",
    )
    .unwrap();
    assert!(
        live.fit_pick(
            &store,
            tickets[0].id,
            &config.service.host,
            JobKind::Build,
            crate::types::Tier::Normal,
            &Default::default()
        )
        .is_some()
    );
    assert_eq!(crate::cli::runner_builds() - before, 2);
}

#[test]
fn live_host_fit_reuses_the_dispatchers_open_store() {
    let (config, _dir, _) = two_hosts("live-fit-store-reuse");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let ticket = ticket(&store, "ready", &[]);
    let lanes = Arc::new(crate::service::LiveLanes {
        config: config.clone().into(),
        yard: PathBuf::from("yard"),
        workers: Default::default(),
        tokens: Default::default(),
        lane_tokens: Default::default(),
    });
    let dispatcher =
        Dispatcher::new(config.clone(), clock, lanes, Arc::new(Shared::new(1))).unwrap();
    crate::store::open_counts::watch(&config.database);
    // The same cache scope that tick opens before it tries any hosts.
    dispatcher.stop_targets.replace(Some(HashMap::new()));
    let mut fits = HashMap::new();
    for round in 0..2 {
        let before = crate::store::open_counts::count(&config.database);
        for host in [config.service.host.as_str(), "fit-host"] {
            let fit = dispatcher.fit_of(
                &mut fits,
                &ticket,
                Tiers {
                    set: crate::types::Tier::Normal,
                    raised: None,
                    diagnose_deep: false,
                },
                host,
            );
            assert_ne!(fit, Fit::Unread, "the real pick must be readable on {host}");
        }
        let after = crate::store::open_counts::count(&config.database);
        eprintln!("fit round {round}: {} new store opens", after - before);
        if round == 1 {
            assert_eq!(after, before, "identical fits must hit the tick cache");
        }
    }
    assert_eq!(
        dispatcher.stop_target_reads.get(),
        1,
        "trying a ticket on two hosts must fold its stop target only once per tick"
    );
    assert_eq!(
        crate::store::open_counts::count(&config.database),
        0,
        "host fitting must use the dispatcher's store, not open one for each pick"
    );
}

/// The real picks of [`crate::service::LiveLanes`], with a green main and
/// passes held until the test lets go of `.1`: what a pass opens as it ends
/// is not the tick's.
struct LivePicks(crate::service::LiveLanes, Arc<Mutex<()>>);

impl Lanes for LivePicks {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        drop(self.1.lock());
        Failing.pass(id, shared)
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn harness_gap(
        &self,
        store: &Store,
        ticket: TicketId,
        host: &str,
        kind: JobKind,
        tier: crate::types::Tier,
    ) -> Option<bool> {
        self.0.harness_gap(store, ticket, host, kind, tier)
    }

    fn pick(
        &self,
        store: &Store,
        ticket: TicketId,
        host: &str,
        kind: JobKind,
        tier: crate::types::Tier,
        quota: &crate::ports::job_runner::QuotaView,
    ) -> Option<crate::ports::job_runner::Pick> {
        self.0.pick(store, ticket, host, kind, tier, quota)
    }

    fn fit_pick(
        &self,
        store: &Store,
        ticket: TicketId,
        host: &str,
        kind: JobKind,
        tier: crate::types::Tier,
        quota: &crate::ports::job_runner::QuotaView,
    ) -> Option<crate::ports::job_runner::Pick> {
        self.0.fit_pick(store, ticket, host, kind, tier, quota)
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

#[test]
fn a_tick_with_a_set_value_picks_with_no_new_store_and_one_config_build() {
    use crate::dispatcher::counts;
    let (config, _dir, _) = two_hosts("live-fit-tick");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    for title in ["a", "b", "c"] {
        ticket(&store, title, &[]);
    }
    crate::settings::set(
        &config,
        &store,
        "jobs.job_timeout_secs",
        Some("7200"),
        "flywheel",
        "slow builds",
    )
    .unwrap();
    let gate = Arc::new(Mutex::new(()));
    let live = crate::service::LiveLanes {
        config: config.clone().into(),
        yard: PathBuf::from("yard"),
        workers: Default::default(),
        tokens: Default::default(),
        lane_tokens: Default::default(),
    };
    let lanes = Arc::new(LivePicks(live, gate.clone()));
    let shared = Arc::new(Shared::new(4));
    let mut dispatcher = Dispatcher::new(config.clone(), clock, lanes, shared).unwrap();
    // No copy of the store is due: its thread opens a store of its own.
    dispatcher.next_backup = Some(Duration::MAX);
    crate::store::open_counts::watch(&config.database);
    let before = counts::now();
    let _held = gate.lock().unwrap();

    dispatcher.tick().unwrap();

    let after = counts::now();
    assert!(after.picks > before.picks, "the tick made no pick");
    assert_eq!(crate::store::open_counts::count(&config.database), 0);
    assert!(after.configs_built - before.configs_built <= 1);
    assert_eq!(
        dispatcher.stop_target_reads.get(),
        3,
        "each of the three tickets has its stop target folded once in the real tick"
    );
    assert!(dispatcher.stop_targets.borrow().is_none());
}

/// D-164-1: a `host:<name>:harness` wait ends on the tick where its
/// holder is no longer marked for that host, with no pass to follow.
#[test]
fn a_harness_wait_ends_on_the_tick_its_ticket_loses_the_host_mark() {
    let (config, _dir) = config("harness-unmarked");
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let mut new = crate::store::testing::new_ticket("marked", &[]);
    new.repo = repo.clone();
    let id = store.new_ticket(&new).unwrap().id;
    let host = config.hosts.keys().next().unwrap().clone();
    store.set_host_mark(id, Some(&host), "surveyor").unwrap();
    // Lanes that cannot read a gap leave the wait as it is.
    let lanes = Arc::new(Gap(Mutex::new(None)));
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher =
        Dispatcher::new(config.clone(), clock.clone(), lanes, shared.clone()).unwrap();
    shared.lock().paused = true;
    let name = crate::store::harness_condition(&host);
    store
        .harness_hold(&name, id, "build", crate::types::Tier::Normal, &[])
        .unwrap();
    dispatcher.tick().unwrap();
    let open = store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].tickets, [id]);
    store.set_host_mark(id, None, "surveyor").unwrap();
    dispatcher.tick().unwrap();
    assert!(store.open_conditions().unwrap().is_empty());
}

/// Lanes that read each harness gap as the test says, and launch nothing.
pub(super) struct Gap(pub(super) Mutex<Option<bool>>);

impl Lanes for Gap {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to launch")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn harness_gap(
        &self,
        _: &Store,
        _: TicketId,
        _: &str,
        _: crate::ports::job_runner::JobKind,
        _: crate::types::Tier,
    ) -> Option<bool> {
        *self.0.lock().unwrap()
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

/// Lanes on which host `refusing` refuses the harness of every review
/// entry until the test lets it fit; a pass notes its host and fails.
struct RefusesReview {
    refusing: String,
    fits: Mutex<bool>,
    ran_on: Mutex<Vec<String>>,
}

impl Lanes for RefusesReview {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        let on = shared.lock().on_host.get(&id).cloned();
        self.ran_on.lock().unwrap().extend(on);
        Failing.pass(id, shared)
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn harness_gap(
        &self,
        _: &Store,
        _: TicketId,
        host: &str,
        kind: JobKind,
        _: crate::types::Tier,
    ) -> Option<bool> {
        Some(!*self.fits.lock().unwrap() && host == self.refusing && kind == JobKind::Review)
    }

    fn pick(
        &self,
        _: &Store,
        _: TicketId,
        _: &str,
        _: JobKind,
        _: crate::types::Tier,
        _: &crate::ports::job_runner::QuotaView,
    ) -> Option<crate::ports::job_runner::Pick> {
        Some(crate::ports::job_runner::Pick {
            paces: Vec::new(),
            chosen: None,
            skipped: vec![(
                "reviewer".to_string(),
                "this host refuses harness codex".to_string(),
            )],
            list: Vec::new(),
            marked: Vec::new(),
            harness_gap: true,
        })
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

/// The `fit:` alerts and clearing notes `yardd` has posted.
fn fit_posts(store: &Store) -> Vec<crate::store::Post> {
    let posts = store.posts_since(Timestamp(0)).unwrap();
    posts
        .into_iter()
        .filter(|post| post.body.starts_with("Wait fit:"))
        .collect()
}

/// models.md M6: a host that refuses the only review harness is offered
/// nothing. The ticket stays ready, `fit:review` opens naming the host
/// and the harness, one alert goes out on the next tick, and the
/// condition closes once the host fits.
#[test]
fn a_host_refusing_the_only_review_harness_is_offered_nothing_and_fit_opens() {
    let (config, _dir) = config("fit-none");
    let host = config.hosts.keys().next().unwrap().clone();
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let lanes = Arc::new(RefusesReview {
        refusing: host.clone(),
        fits: Mutex::new(false),
        ran_on: Mutex::new(Vec::new()),
    });
    let shared = Arc::new(Shared::new(4));
    let mut dispatcher = Dispatcher::new(config.clone(), clock, lanes.clone(), shared).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), []);
    let open = store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].name, "fit:review");
    assert_eq!(open[0].role, config.alerts.host.first());
    assert_eq!(open[0].tickets, [id]);
    let detail = open[0].detail.as_deref().unwrap();
    assert!(detail.contains(&host), "{detail}");
    assert!(detail.contains("refuses harness codex"), "{detail}");
    assert!(!store.is_claimed(id).unwrap());
    assert!(placed(&store.events(id).unwrap()).is_none());
    assert!(fit_posts(&store).is_empty());

    assert_eq!(dispatcher.tick().unwrap(), []);
    assert_eq!(dispatcher.tick().unwrap(), []);
    let posts = fit_posts(&store);
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(posts[0].addressee, config.alerts.host.first());
    assert!(posts[0].body.contains("review"), "{}", posts[0].body);
    assert!(posts[0].body.contains("codex"), "{}", posts[0].body);

    *lanes.fits.lock().unwrap() = true;
    assert_eq!(dispatcher.tick().unwrap(), [id]);
    dispatcher.settle();
    assert!(store.open_conditions().unwrap().is_empty());
    assert_eq!(fit_posts(&store).len(), 2);
}

/// models.md M6 (the D-164-1 wait's old checks, kept for `fit:<step>`):
/// two tickets no host fits open one condition naming both, one alert
/// goes out for it, and a ticket leaving it (a close runs where it is
/// placed) leaves the other holding it.
#[test]
fn two_unfit_tickets_share_one_condition_and_one_alert_and_leave_it_one_at_a_time() {
    let (config, _dir) = config("fit-two");
    let host = config.hosts.keys().next().unwrap().clone();
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let (a, b) = (ticket(&store, "a", &[]).id, ticket(&store, "b", &[]).id);
    let lanes = Arc::new(RefusesReview {
        refusing: host,
        fits: Mutex::new(false),
        ran_on: Mutex::new(Vec::new()),
    });
    let mut dispatcher =
        Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(4))).unwrap();

    for _ in 0..3 {
        assert_eq!(dispatcher.tick().unwrap(), []);
    }
    let open = store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].name, "fit:review");
    assert_eq!(open[0].tickets, [a, b]);
    assert_eq!(fit_posts(&store).len(), 1, "{:?}", fit_posts(&store));

    store
        .request_close(
            b,
            "close.requested",
            &json!({"reason": "abandon", "by": "owner"}),
        )
        .unwrap();
    assert_eq!(dispatcher.tick().unwrap(), [b]);
    dispatcher.settle();
    let open = store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].tickets, [a]);
    assert_eq!(fit_posts(&store).len(), 1, "{:?}", fit_posts(&store));
}

/// The test config with a second host that runs in this process,
/// `fit-host`.
pub(super) fn two_hosts(name: &str) -> (Config, TempDir, String) {
    let (mut config, dir) = config(name);
    let host = config.hosts.keys().next().unwrap().clone();
    let second = config.hosts[&host].clone();
    config.hosts.insert("fit-host".to_string(), second);
    (config, dir, host)
}

/// models.md M6: with a second host that runs the review harness, the
/// ticket the first host refuses is offered to the second, and no
/// condition opens.
#[test]
fn a_second_host_that_fits_is_offered_the_ticket() {
    let (config, _dir, refusing) = two_hosts("fit-second");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let lanes = Arc::new(RefusesReview {
        refusing,
        fits: Mutex::new(false),
        ran_on: Mutex::new(Vec::new()),
    });
    let shared = Arc::new(Shared::new(4));
    let mut dispatcher = Dispatcher::new(config, clock, lanes.clone(), shared).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), [id]);
    dispatcher.settle();
    assert_eq!(*lanes.ran_on.lock().unwrap(), ["fit-host"]);
    assert!(store.open_conditions().unwrap().is_empty());
}

/// Lanes on which each `(host, step)` in `refusing` has no entry it can
/// run, whatever the ticket; a pass notes its host and fails. A pick of a
/// refused step names the host in the entry's refusal.
pub(super) struct RefusesSteps {
    pub(super) refusing: Vec<(String, JobKind)>,
    pub(super) ran_on: Mutex<Vec<String>>,
}

impl Lanes for RefusesSteps {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        let on = shared.lock().on_host.get(&id).cloned();
        self.ran_on.lock().unwrap().extend(on);
        Failing.pass(id, shared)
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn harness_gap(
        &self,
        _: &Store,
        _: TicketId,
        host: &str,
        kind: JobKind,
        _: crate::types::Tier,
    ) -> Option<bool> {
        Some(self.refusing.contains(&(host.to_string(), kind)))
    }

    fn pick(
        &self,
        _: &Store,
        _: TicketId,
        host: &str,
        kind: JobKind,
        _: crate::types::Tier,
        _: &crate::ports::job_runner::QuotaView,
    ) -> Option<crate::ports::job_runner::Pick> {
        let refused = self.refusing.contains(&(host.to_string(), kind));
        Some(crate::ports::job_runner::Pick {
            paces: Vec::new(),
            chosen: None,
            skipped: match refused {
                true => vec![(
                    format!("{kind}-entry"),
                    format!("this host refuses harness h-{host}-{kind}"),
                )],
                false => Vec::new(),
            },
            list: Vec::new(),
            marked: Vec::new(),
            harness_gap: refused,
        })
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

/// models.md M6, D-502-1: a close request needs no model, so a ready
/// ticket no host fits is still closed: it is placed and its pass runs.
#[test]
fn a_close_request_runs_on_a_ready_ticket_no_host_fits() {
    let (config, _dir) = config("fit-close");
    let host = config.hosts.keys().next().unwrap().clone();
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "abandoned", &[]).id;
    let lanes = Arc::new(RefusesSteps {
        refusing: vec![(host.clone(), JobKind::Review)],
        ran_on: Mutex::new(Vec::new()),
    });
    let mut dispatcher =
        Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(4))).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), []);
    assert_eq!(store.open_conditions().unwrap().len(), 1);
    store
        .request_close(
            id,
            "close.requested",
            &json!({"reason": "abandon", "by": "owner"}),
        )
        .unwrap();

    assert_eq!(dispatcher.tick().unwrap(), [id]);
    dispatcher.settle();
    assert_eq!(*lanes.ran_on.lock().unwrap(), [host]);
    assert!(store.open_conditions().unwrap().is_empty());
}

/// t-895: a ticket parked with an open PR, then asked to close, gets a
/// pass on the next tick: the dispatcher launches the close past the park.
/// A park written after the request leaves it pending too.
#[test]
fn a_parked_ticket_asked_to_close_is_launched_by_the_next_tick() {
    for park_first in [true, false] {
        let (config, _dir) = config(&format!("fit-parked-close-{park_first}"));
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "parked", &[]).id;
        let park = json!({"reason": "merge_conflict", "step": "check", "seen": "", "logs": []});
        let close = json!({"reason": "abandon", "by": "owner"});
        if park_first {
            store.append_event(id, "parked", &park).unwrap();
            store.request_close(id, "close.requested", &close).unwrap();
        } else {
            store.request_close(id, "close.requested", &close).unwrap();
            store.append_event(id, "parked", &park).unwrap();
        }
        let lanes = Arc::new(RefusesSteps {
            refusing: Vec::new(),
            ran_on: Mutex::new(Vec::new()),
        });
        let mut dispatcher =
            Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(4))).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), [id], "park first {park_first}");
        dispatcher.settle();
        assert_eq!(lanes.ran_on.lock().unwrap().len(), 1, "{park_first}");
    }
}

/// models.md M6, D-502-1: a ready ticket already placed on a host runs
/// there, to park `host_fit` at the step the host refuses: placement
/// does not hold it back behind `fit:<step>`.
#[test]
fn a_ready_ticket_already_placed_on_an_unfit_host_runs_there() {
    let (config, _dir) = config("fit-placed");
    let host = config.hosts.keys().next().unwrap().clone();
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "placed", &[]).id;
    store
        .append_event(id, PLACED, &json!({"host": host}))
        .unwrap();
    let lanes = Arc::new(RefusesSteps {
        refusing: vec![(host.clone(), JobKind::Review)],
        ran_on: Mutex::new(Vec::new()),
    });
    let mut dispatcher =
        Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(4))).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), [id]);
    dispatcher.settle();
    assert_eq!(*lanes.ran_on.lock().unwrap(), [host]);
    assert!(store.open_conditions().unwrap().is_empty());
}

/// models.md M6: with host A unable to run the build and host B unable
/// to run the review, the condition names each host's own step and the
/// entry it refuses there, not the earliest step on both.
#[test]
fn fit_names_each_hosts_own_failing_step_and_refusal() {
    let (config, _dir, first) = two_hosts("fit-own-steps");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let lanes = Arc::new(RefusesSteps {
        refusing: vec![
            (first.clone(), JobKind::Build),
            ("fit-host".to_string(), JobKind::Review),
        ],
        ran_on: Mutex::new(Vec::new()),
    });
    let mut dispatcher = Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(4))).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), []);
    let open = store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].name, "fit:build");
    assert_eq!(open[0].tickets, [id]);
    let detail = open[0].detail.as_deref().unwrap();
    assert!(
        detail.contains(&format!(
            "{first}: build: build-entry (this host refuses harness h-{first}-build)"
        )),
        "{detail}"
    );
    assert!(
        detail.contains(
            "fit-host: review: review-entry (this host refuses harness h-fit-host-review)"
        ),
        "{detail}"
    );
}

/// models.md M6: when a host that fits is kept from the ticket only by
/// its gauge reading, an unfit host does not make the ticket's wait
/// `fit:<step>`.
#[test]
fn an_unfit_host_does_not_open_fit_while_a_fitting_host_has_no_reading() {
    let (config, _dir, refusing) = two_hosts("fit-unread-gauge");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    ticket(&store, "a", &[]);
    let lanes = Arc::new(RefusesSteps {
        refusing: vec![(refusing, JobKind::Review)],
        ran_on: Mutex::new(Vec::new()),
    });
    let shared = Arc::new(Shared::new(4));
    shared.slots("fit-host").await_gauges();
    let mut dispatcher = Dispatcher::new(config, clock, lanes, shared).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), []);
    assert!(store.open_conditions().unwrap().is_empty());
}

/// models.md M6: a fit that cannot be read is no fit: the ticket is
/// offered to no host, and no `fit:<step>` opens for a read that failed.
#[test]
fn a_fit_that_cannot_be_read_offers_the_ticket_to_no_host() {
    let (config, _dir) = config("fit-unreadable");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let lanes = Arc::new(Gap(Mutex::new(None)));
    let mut dispatcher = Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(4))).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), []);
    assert!(placed(&store.events(id).unwrap()).is_none());
    assert!(!store.is_claimed(id).unwrap());
    assert!(store.open_conditions().unwrap().is_empty());
}

/// models.md M6: a `host_fit` park stays while the fit cannot be read.
#[test]
fn a_host_fit_park_stays_while_the_fit_cannot_be_read() {
    let (config, _dir) = config("fit-park-unreadable");
    let host = config.hosts.keys().next().unwrap().clone();
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = parked_unfit(&store, &host);
    let lanes = Arc::new(Gap(Mutex::new(None)));
    let shared = Arc::new(Shared::new(4));
    shared.lock().paused = true;
    let mut dispatcher = Dispatcher::new(config, clock, lanes.clone(), shared).unwrap();

    dispatcher.tick().unwrap();
    assert_eq!(stopped(&store.events(id).unwrap()), Some("parked"));

    *lanes.0.lock().unwrap() = Some(false);
    dispatcher.tick().unwrap();
    assert_eq!(stopped(&store.events(id).unwrap()), None);
}

/// Lanes that fit, and replace the ticket's `host_fit` park with a
/// `job_failed` one the first time the dispatcher reads a fit: a role
/// released the first park, and a pass parked the ticket again.
struct ReplacesPark {
    store: Mutex<Store>,
    id: TicketId,
    done: Mutex<bool>,
}

impl Lanes for ReplacesPark {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to launch")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn harness_gap(
        &self,
        _: &Store,
        _: TicketId,
        _: &str,
        _: JobKind,
        _: crate::types::Tier,
    ) -> Option<bool> {
        if !std::mem::replace(&mut *self.done.lock().unwrap(), true) {
            let store = self.store.lock().unwrap();
            store
                .append_event(self.id, UNPARKED, &json!({"by": "switchyard"}))
                .unwrap();
            let park = ParkReport {
                step: Step::Review,
                reason: ParkReason::JobFailed,
                seen: "the job failed".to_string(),
                logs: Vec::new(),
            };
            store
                .append_event(self.id, "parked", &serde_json::to_value(&park).unwrap())
                .unwrap();
        }
        Some(false)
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

/// models.md M6: the dispatcher ends only the `host_fit` park it read:
/// one a role released and a pass replaced with another cause since is
/// left for its taker.
#[test]
fn ending_a_host_fit_park_leaves_a_park_that_replaced_it() {
    let (config, _dir) = config("fit-park-replaced");
    let host = config.hosts.keys().next().unwrap().clone();
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = parked_unfit(&store, &host);
    let lanes = Arc::new(ReplacesPark {
        store: Mutex::new(Store::open(&config.database, clock.clone()).unwrap()),
        id,
        done: Mutex::new(false),
    });
    let shared = Arc::new(Shared::new(4));
    shared.lock().paused = true;
    let mut dispatcher = Dispatcher::new(config, clock, lanes, shared).unwrap();

    dispatcher.tick().unwrap();

    let events = store.events(id).unwrap();
    assert_eq!(stopped(&events), Some("parked"));
    assert_eq!(events.last().unwrap().payload["reason"], "job_failed");
}

/// A ticket placed on `host` and parked `host_fit` at its review.
fn parked_unfit(store: &Store, host: &str) -> TicketId {
    let id = ticket(store, "parked", &[]).id;
    store
        .append_event(id, PLACED, &json!({"host": host}))
        .unwrap();
    let park = ParkReport {
        step: Step::Review,
        reason: ParkReason::HostFit,
        seen: format!("host {host} can run no entry of the step"),
        logs: Vec::new(),
    };
    store
        .append_event(id, "parked", &serde_json::to_value(&park).unwrap())
        .unwrap();
    id
}

/// models.md M6: a `host_fit` park ends on the tick a config change
/// makes its host fit, and not before.
#[test]
fn access_only_host_fit_park_stays_even_when_host_fits() {
    let (mut config, _dir) = config("fit-access-only");
    config.repos.get_mut("example/widgets").unwrap().access_only = true;
    let host = config.hosts.keys().next().unwrap().clone();
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = parked_unfit(&store, &host);
    let lanes = Arc::new(RefusesReview {
        refusing: host,
        fits: Mutex::new(true),
        ran_on: Mutex::new(Vec::new()),
    });
    let mut dispatcher = Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(4))).unwrap();
    dispatcher.tick().unwrap();
    assert_eq!(stopped(&store.events(id).unwrap()), Some("parked"));
}

#[test]
fn a_host_fit_park_ends_once_its_host_fits() {
    let (config, _dir) = config("fit-unpark");
    let host = config.hosts.keys().next().unwrap().clone();
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = parked_unfit(&store, &host);
    let lanes = Arc::new(RefusesReview {
        refusing: host,
        fits: Mutex::new(false),
        ran_on: Mutex::new(Vec::new()),
    });
    let shared = Arc::new(Shared::new(4));
    shared.lock().paused = true;
    let mut dispatcher = Dispatcher::new(config, clock, lanes.clone(), shared).unwrap();

    dispatcher.tick().unwrap();
    assert_eq!(stopped(&store.events(id).unwrap()), Some("parked"));

    *lanes.fits.lock().unwrap() = true;
    dispatcher.tick().unwrap();
    let events = store.events(id).unwrap();
    assert_eq!(stopped(&events), None);
    assert_eq!(events.last().unwrap().name, UNPARKED);
}

/// Lanes on which every host's `deep` diagnosis has no entry it can run,
/// and every other step fits.
struct RefusesDeepDiagnosis;

impl Lanes for RefusesDeepDiagnosis {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to launch")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn harness_gap(
        &self,
        _: &Store,
        _: TicketId,
        _: &str,
        kind: JobKind,
        tier: crate::types::Tier,
    ) -> Option<bool> {
        Some(kind == JobKind::Diagnose && tier == crate::types::Tier::Deep)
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

/// A bug, which diagnoses first, whose diagnosis a role ran again when
/// `again`.
fn diagnosed_bug(store: &Store, again: bool) -> TicketId {
    let mut new = new_ticket("bug", &[]);
    new.kind = crate::store::TicketKind::Bug;
    let id = store.new_ticket(&new).unwrap().id;
    if again {
        store
            .append_event(id, "diagnose.again", &json!({"by": "surveyor"}))
            .unwrap();
    }
    id
}

/// models.md M6 (F-2286): a diagnosis a role ran again walks the `deep`
/// list, so fit reads that list for it: a host whose `deep` list is
/// refused entirely is unfit, though the ordinary one fits, and the
/// ticket waits on `fit:diagnose`. The ordinary diagnosis fits.
#[test]
fn a_diagnosis_run_again_is_fitted_on_the_deep_list() {
    let (config, _dir) = config("fit-deep-diagnose");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let ordinary = diagnosed_bug(&store, false);
    let mut dispatcher = Dispatcher::new(
        config.clone(),
        clock.clone(),
        Arc::new(RefusesDeepDiagnosis),
        Arc::new(Shared::new(4)),
    )
    .unwrap();
    assert_eq!(dispatcher.tick().unwrap(), [ordinary]);
    dispatcher.settle();
    assert!(store.open_conditions().unwrap().is_empty());

    let again = diagnosed_bug(&store, true);
    dispatcher.tick().unwrap();
    let open = store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].name, "fit:diagnose");
    assert_eq!(open[0].tickets, [again]);
    assert!(placed(&store.events(again).unwrap()).is_none());
}

/// models.md M6 (F-2286): a `host_fit` park of a diagnosis run again
/// stays while its `deep` list is refused, though the ordinary list
/// fits: the park is not ended and made again by the next pass.
#[test]
fn a_host_fit_park_at_a_diagnosis_run_again_stays_while_the_deep_list_is_refused() {
    let (config, _dir) = config("fit-deep-park");
    let host = config.hosts.keys().next().unwrap().clone();
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = diagnosed_bug(&store, true);
    store
        .append_event(id, PLACED, &json!({"host": host}))
        .unwrap();
    let park = ParkReport {
        step: Step::Diagnose,
        reason: ParkReason::HostFit,
        seen: format!("host {host} can run no entry of the step"),
        logs: Vec::new(),
    };
    store
        .append_event(id, "parked", &serde_json::to_value(&park).unwrap())
        .unwrap();
    let shared = Arc::new(Shared::new(4));
    shared.lock().paused = true;
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(RefusesDeepDiagnosis), shared).unwrap();

    dispatcher.tick().unwrap();
    dispatcher.tick().unwrap();

    assert_eq!(stopped(&store.events(id).unwrap()), Some("parked"));
}

/// models.md M6: a `host:` mark that moves a `host_fit` park to a host
/// that fits ends the park on the next tick.
#[test]
fn a_host_mark_to_a_host_that_fits_ends_a_host_fit_park() {
    let (config, _dir, refusing) = two_hosts("fit-mark");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = parked_unfit(&store, &refusing);
    let lanes = Arc::new(RefusesReview {
        refusing: refusing.clone(),
        fits: Mutex::new(false),
        ran_on: Mutex::new(Vec::new()),
    });
    let shared = Arc::new(Shared::new(4));
    shared.lock().paused = true;
    let mut dispatcher = Dispatcher::new(config, clock, lanes, shared).unwrap();

    dispatcher.tick().unwrap();
    assert_eq!(stopped(&store.events(id).unwrap()), Some("parked"));

    store
        .set_host_mark(id, Some("fit-host"), "surveyor")
        .unwrap();
    store
        .move_placement(id, &refusing, "fit-host", "surveyor", false)
        .unwrap();
    dispatcher.tick().unwrap();
    assert_eq!(stopped(&store.events(id).unwrap()), None);
}
