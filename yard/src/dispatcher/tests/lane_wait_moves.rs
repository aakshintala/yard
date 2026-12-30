//! A placed ticket moved to a free host after a long wait for a lane
//! (parks.md section 3, "Moved after a lane wait").

use std::net::{TcpListener, TcpStream};

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::JobState;
use crate::ports::job_runner::remote::Connection;
use crate::worker::protocol::Message;

#[test]
fn failed_over_cap_write_does_not_strand_a_waiter() {
    let mut rig = rig("over-cap-write-fails", |config| {
        let host = config.hosts.get_mut(&config.service.host).unwrap();
        host.lanes = 2;
        host.builds = 1;
    });
    rig.store
        .set_caps(
            &rig.from,
            crate::store::Caps {
                lanes: 1,
                builds: 1,
            },
        )
        .unwrap();
    rig.shared.slots(&rig.from).set_cap(1);
    rig.filler(&rig.from);
    let id = ticket(&rig.store, "slot waiter", &[]).id;
    rig.store
        .set_priority(id, crate::types::Priority::Urgent, "chief", Some("urgent"))
        .unwrap();
    rig.store
        .append_event(id, "placed", &json!({"host": rig.from}))
        .unwrap();
    let who = holder(&rig.from);
    let lease = Duration::from_secs(3600);
    rig.store.claim(id, &who, lease).unwrap();
    rig.store.record_slot_wait(id, "job", "full").unwrap();
    rig.store
        .begin_slot_wait(crate::store::Held {
            ticket: id,
            holder: &who,
            lease,
        })
        .unwrap();
    let db = rusqlite::Connection::open(&rig.dispatcher.config.database).unwrap();
    db.execute_batch("CREATE TRIGGER fail_over_cap BEFORE INSERT ON events WHEN NEW.name = 'lane.over_cap' BEGIN SELECT RAISE(ABORT, 'injected over-cap write failure'); END;").unwrap();
    assert!(
        admit(
            &rig.store,
            &rig.dispatcher.config,
            &*rig.lanes,
            &rig.shared,
            id,
            None,
            &mut Default::default(),
        )
        .is_err(),
        "direct admission must report the write failure"
    );
    assert!(!rig.shared.lock().running.contains(&id));
    assert!(!rig.shared.lock().on_host.contains_key(&id));
    assert!(rig.shared.slots(&rig.from).kept().is_none());
    assert!(rig.dispatcher.tick().is_err(), "injected write must fail");
    assert!(!rig.shared.lock().running.contains(&id));
    assert!(!rig.shared.lock().on_host.contains_key(&id));
    assert!(rig.shared.slots(&rig.from).kept().is_none());
    db.execute_batch("DROP TRIGGER fail_over_cap;").unwrap();
    rig.tick();
    let running = rig.shared.lock().running.contains(&id);
    let kept = rig.shared.slots(&rig.from).kept();
    assert_eq!(
        rig.ran_on(id),
        [rig.from.clone()],
        "failed admission must be retried; running={running}, kept={kept:?}"
    );
    assert!(rig.lanes.kept.lock().unwrap().contains(&(id, id)));
    assert_eq!(
        rig.store
            .last_event_named(id, "lane.over_cap")
            .unwrap()
            .unwrap()["host"],
        rig.from
    );
}

#[test]
fn failed_over_cap_write_releases_a_review_worker_slot() {
    let rig = rig("over-cap-review-write-fails", |config| {
        let host = config.hosts.get_mut(&config.service.host).unwrap();
        host.lanes = 2;
        host.builds = 1;
    });
    rig.store
        .set_caps(
            &rig.from,
            crate::store::Caps {
                lanes: 1,
                builds: 1,
            },
        )
        .unwrap();
    let review_slots = rig.shared.slots(crate::store::REVIEW_WORKER);
    review_slots.set_cap(1);
    rig.filler(&rig.from);
    let id = ticket(&rig.store, "review slot waiter", &[]).id;
    rig.store
        .set_priority(id, crate::types::Priority::Urgent, "chief", Some("urgent"))
        .unwrap();
    rig.store
        .append_event(id, "placed", &json!({"host": rig.from}))
        .unwrap();
    let who = holder(&rig.from);
    let lease = Duration::from_secs(3600);
    rig.store.claim(id, &who, lease).unwrap();
    let run = rig.store.start_run(id, &rig.from).unwrap();
    let job = rig.store.new_job(run, id, JobKind::Review).unwrap();
    rig.store
        .order_review(&job.key, &crate::types::CommitSha("head".into()))
        .unwrap();
    rig.store.record_slot_wait(id, &job.key, "full").unwrap();
    rig.store
        .begin_slot_wait(crate::store::Held {
            ticket: id,
            holder: &who,
            lease,
        })
        .unwrap();
    let db = rusqlite::Connection::open(&rig.dispatcher.config.database).unwrap();
    db.execute_batch("CREATE TRIGGER fail_over_cap BEFORE INSERT ON events WHEN NEW.name = 'lane.over_cap' BEGIN SELECT RAISE(ABORT, 'injected over-cap write failure'); END;").unwrap();
    let attempt = || {
        admit(
            &rig.store,
            &rig.dispatcher.config,
            &*rig.lanes,
            &rig.shared,
            id,
            None,
            &mut Default::default(),
        )
    };
    let error = attempt().unwrap_err();
    assert!(
        error
            .to_string()
            .contains("injected over-cap write failure")
    );
    assert!(!rig.shared.lock().running.contains(&id));
    assert!(
        review_slots.kept().is_none(),
        "failed admission must release the review worker's slot"
    );
    db.execute_batch("DROP TRIGGER fail_over_cap;").unwrap();
    assert_eq!(attempt().unwrap().unwrap(), rig.from);
    assert_eq!(review_slots.kept().map(|(ticket, _)| ticket), Some(id));
}

pub(super) type OnPass = Box<dyn Fn(TicketId, &str, &Shared, &Store) + Send>;

/// Each pass claims its ticket on the host it runs on, as the conductor's
/// does, notes that host, and ends `Done`. A worktree removal is noted.
pub(super) struct Moves {
    database: PathBuf,
    clock: Arc<FakeClock>,
    service: String,
    ran_on: Mutex<Vec<(TicketId, String)>>,
    /// The ticket a build slot was kept for as each pass began, with the
    /// pass's ticket.
    pub(super) kept: Mutex<Vec<(TicketId, TicketId)>>,
    removed: Mutex<Vec<(String, TicketId)>>,
    /// What a test has each pass do on its host, after the claim.
    pub(super) on_pass: Mutex<Option<OnPass>>,
    /// Tickets whose pass takes a job slot on its host, or waits for one.
    job_cap: Mutex<Vec<TicketId>>,
    /// The jobs that got a slot, with the host.
    started: Mutex<Vec<(TicketId, String)>>,
}

impl Lanes for Moves {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        let host = shared.lock().on_host.get(&id).cloned();
        let host = host.unwrap_or_else(|| self.service.clone());
        self.ran_on.lock().unwrap().push((id, host.clone()));
        if let Some((kept, _)) = shared.slots(&host).kept() {
            self.kept.lock().unwrap().push((id, kept));
        }
        let store = Store::open(&self.database, self.clock.clone()).unwrap();
        if !store.is_claimed(id).unwrap() {
            store
                .claim(id, &holder(&host), Duration::from_secs(3600))
                .unwrap();
        }
        if let Some(on_pass) = self.on_pass.lock().unwrap().as_ref() {
            on_pass(id, &host, shared, &store);
        }
        // A job of a ticket that waits for a slot asks the host's real job
        // slots, as the gate does; the slot it takes stays taken.
        if self.job_cap.lock().unwrap().contains(&id) {
            let ask = crate::service::gate::JobAsk {
                ticket: Some(id),
                repo: store.ticket(id).unwrap().repo,
                fix: false,
            };
            let rank = crate::service::gate::Rank {
                level: store.ticket(id).unwrap().priority,
                not_fix: true,
                fixes_main_at: None,
                urgent_at: None,
                unmarked: true,
                unclaimed: false,
                claimed_at: store.claimed_at(id).unwrap(),
                ticket: id,
            };
            let key = format!("job-{id}");
            if let Err(full) = shared
                .slots(&host)
                .take_job(&key, &ask, rank, &HashMap::new())
            {
                let held = crate::ports::HeldBy::JobCap {
                    ahead: full.ahead,
                    placed: true,
                    host,
                };
                return Ok(Report {
                    outcome: Outcome::Wait {
                        step: Step::Build,
                        on: Wait::Held(Duration::from_secs(1), held),
                    },
                    alerts: Vec::new(),
                });
            }
            self.started.lock().unwrap().push((id, host));
        }
        Ok(Report {
            outcome: Outcome::Done,
            alerts: Vec::new(),
        })
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn remove_worktree(&self, host: &str, _: &str, ticket: TicketId) -> Result<(), PortError> {
        self.removed
            .lock()
            .unwrap()
            .push((host.to_string(), ticket));
        Ok(())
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
fn a_two_hour_build_slot_wait_goes_on_over_the_lane_cap() {
    let mut rig = rig("old-slot-wait", |config| {
        let host = config.hosts.get_mut(&config.service.host).unwrap();
        host.lanes = 2;
        host.builds = 1;
    });
    queue_a_build(&rig, &rig.to.clone());
    rig.store
        .set_caps(
            &rig.from,
            crate::store::Caps {
                lanes: 1,
                builds: 1,
            },
        )
        .unwrap();
    rig.shared.slots(&rig.from).set_cap(1);
    let id = ticket(&rig.store, "slot waiter", &[]).id;
    rig.store
        .append_event(id, "placed", &json!({"host": rig.from}))
        .unwrap();
    let who = holder(&rig.from);
    let lease = Duration::from_secs(3600);
    rig.store.claim(id, &who, lease).unwrap();
    rig.store.record_slot_wait(id, "job", "full").unwrap();
    rig.store
        .begin_slot_wait(crate::store::Held {
            ticket: id,
            holder: &who,
            lease,
        })
        .unwrap();
    rig.advance(7200);
    rig.filler(&rig.from);
    rig.tick();
    assert_eq!(rig.ran_on(id), [rig.from.clone()]);
    assert!(rig.lanes.kept.lock().unwrap().contains(&(id, id)));
}

fn slot_wait_rig(name: &str, capacity: u32) -> Rig {
    slot_wait_rig_with(name, capacity, |_| {})
}

fn slot_wait_rig_with(name: &str, capacity: u32, edit: impl FnOnce(&mut Config)) -> Rig {
    let rig = rig(name, |config| {
        let host = config.hosts.get_mut(&config.service.host).unwrap();
        host.lanes = capacity;
        host.builds = 2;
        edit(config);
    });
    rig.store
        .set_caps(
            &rig.from,
            crate::store::Caps {
                lanes: 1,
                builds: 2,
            },
        )
        .unwrap();
    let slots = rig.shared.slots(&rig.from);
    slots.set_cap(2);
    slots.set_clock(rig.clock.clone());
    rig
}

fn start_slot_wait(rig: &Rig) -> TicketId {
    start_slot_wait_with_lease(rig, Duration::from_secs(30000))
}

fn start_slot_wait_with_lease(rig: &Rig, lease: Duration) -> TicketId {
    let id = ticket(&rig.store, "slot waiter", &[]).id;
    rig.store
        .append_event(id, "placed", &json!({"host": rig.from}))
        .unwrap();
    let who = holder(&rig.from);
    rig.store.claim(id, &who, lease).unwrap();
    rig.store.record_slot_wait(id, "job", "full").unwrap();
    rig.store
        .begin_slot_wait(crate::store::Held {
            ticket: id,
            holder: &who,
            lease,
        })
        .unwrap();
    id
}

#[test]
fn a_slot_wait_before_two_hours_and_one_at_capacity_wait_for_a_lane() {
    let mut short = slot_wait_rig("short-slot", 2);
    let id = start_slot_wait(&short);
    short.advance(7140);
    short.filler(&short.from);
    short.tick();
    assert!(short.ran_on(id).is_empty());
    assert_eq!(
        short.store.open_wait(id).unwrap().unwrap().reason,
        "lane_cap"
    );

    let mut full = slot_wait_rig("old-slot-capacity", 1);
    queue_a_build(&full, &full.to.clone());
    let id = start_slot_wait(&full);
    full.advance(7200);
    full.filler(&full.from);
    full.tick();
    assert!(full.ran_on(id).is_empty());
    assert_eq!(
        full.store.open_wait(id).unwrap().unwrap().reason,
        "lane_cap"
    );
}

#[test]
fn a_repeated_slot_timeout_keeps_the_first_ask_age() {
    let mut rig = slot_wait_rig("old-slot-retry", 2);
    queue_a_build(&rig, &rig.to.clone());
    let id = start_slot_wait(&rig);
    let slots = rig.shared.slots(&rig.from);
    slots.reserve("busy-a", None);
    slots.reserve("busy-b", None);
    let need = crate::service::gate::Need {
        ticket: Some(id),
        ..Default::default()
    };
    assert!(slots.take("job.slot.1", Duration::ZERO, &need).is_err());
    rig.advance(7100);
    let who = holder(&rig.from);
    let held = crate::store::Held {
        ticket: id,
        holder: &who,
        lease: Duration::from_secs(30000),
    };
    rig.store.resume_slot_wait(held).unwrap();
    rig.store.record_slot_wait(id, "job-again", "full").unwrap();
    rig.store.begin_slot_wait(held).unwrap();
    rig.advance(100);
    slots.free_key("busy-a");
    rig.filler(&rig.from);
    rig.tick();
    assert_eq!(rig.ran_on(id), [rig.from.clone()]);
    assert!(rig.lanes.kept.lock().unwrap().contains(&(id, id)));
}

#[test]
fn the_longest_slot_wait_gets_the_one_over_cap_place() {
    let mut rig = slot_wait_rig_with("old-slot-order", 3, |config| {
        let repo = config.repos.get_mut("example/widgets").unwrap();
        repo.share_milestones = vec!["app".to_string()];
        repo.share_percent = 25;
    });
    queue_a_build(&rig, &rig.to.clone());
    let oldest = start_slot_wait_with_lease(&rig, Duration::from_secs(7200));
    rig.store
        .set_priority(oldest, crate::types::Priority::Low, "chief", None)
        .unwrap();
    rig.store.set_milestone(oldest, Some("one")).unwrap();
    rig.advance(60);
    let newer = start_slot_wait(&rig);
    rig.store
        .set_priority(newer, crate::types::Priority::Low, "chief", None)
        .unwrap();
    rig.store.set_milestone(newer, Some("app")).unwrap();
    rig.advance(7200);
    assert!(!rig.store.is_claimed(oldest).unwrap());
    assert!(rig.store.is_claimed(newer).unwrap());
    let filler = rig.filler(&rig.from);
    rig.store.set_milestone(filler, Some("one")).unwrap();
    *rig.lanes.on_pass.lock().unwrap() = Some(Box::new(move |id, host, _, store| {
        if id == oldest {
            let who = holder(host);
            store
                .resume_slot_wait(crate::store::Held {
                    ticket: id,
                    holder: &who,
                    lease: Duration::from_secs(30000),
                })
                .unwrap();
        }
    }));
    rig.tick();
    assert_eq!(rig.ran_on(oldest), [rig.from.clone()]);
    assert!(rig.ran_on(newer).is_empty());
}

#[test]
fn urgent_waiter_precedes_old_waiter_and_shares_its_one_over_cap_place() {
    let mut rig = slot_wait_rig("old-slot-urgent", 3);
    queue_a_build(&rig, &rig.to.clone());
    let old = start_slot_wait(&rig);
    rig.advance(7200);
    rig.filler(&rig.from);
    let urgent = start_slot_wait(&rig);
    rig.store
        .set_priority(
            urgent,
            crate::types::Priority::Urgent,
            "chief",
            Some("needed now"),
        )
        .unwrap();
    *rig.lanes.on_pass.lock().unwrap() = Some(Box::new(move |id, host, _, store| {
        if id == urgent {
            let who = holder(host);
            store
                .resume_slot_wait(crate::store::Held {
                    ticket: id,
                    holder: &who,
                    lease: Duration::from_secs(30000),
                })
                .unwrap();
        }
    }));
    rig.tick();
    assert_eq!(rig.ran_on(urgent), [rig.from.clone()]);
    assert!(rig.ran_on(old).is_empty());
    assert!(rig.lanes.kept.lock().unwrap().contains(&(urgent, urgent)));
}

#[test]
fn a_drained_lane_host_does_not_admit_a_review_waiter_over_cap() {
    let mut rig = slot_wait_rig("drained-review-slot", 2);
    let host = rig.from.clone();
    rig.filler(&host);
    rig.store.set_job_cap(&host, 0).unwrap();
    let id = ticket(&rig.store, "urgent review", &[]).id;
    rig.store
        .set_priority(id, crate::types::Priority::Urgent, "owner", Some("needed"))
        .unwrap();
    rig.store
        .append_event(id, "placed", &json!({"host": host}))
        .unwrap();
    let who = holder(&host);
    let lease = Duration::from_secs(30000);
    rig.store.claim(id, &who, lease).unwrap();
    let run = rig.store.start_run(id, &host).unwrap();
    let job = rig.store.new_job(run, id, JobKind::Verify).unwrap();
    rig.store
        .order_review(&job.key, &crate::types::CommitSha("head".into()))
        .unwrap();
    rig.store.record_slot_wait(id, &job.key, "full").unwrap();
    rig.store
        .begin_slot_wait(crate::store::Held {
            ticket: id,
            holder: &who,
            lease,
        })
        .unwrap();
    rig.shared.slots(crate::store::REVIEW_WORKER).set_cap(1);
    rig.tick();
    assert!(rig.ran_on(id).is_empty());
    assert!(
        rig.shared
            .slots(crate::store::REVIEW_WORKER)
            .kept()
            .is_none()
    );
}

#[test]
fn late_pause_releases_a_review_workers_unstarted_keep() {
    struct PauseDuringKeep(Arc<Shared>);
    impl Clock for PauseDuringKeep {
        fn now(&self) -> Timestamp {
            Timestamp(1_000)
        }
        fn monotonic(&self) -> Duration {
            self.0.lock().paused = true;
            Duration::ZERO
        }
    }
    let rig = slot_wait_rig("late-pause-review-keep", 2);
    let host = rig.from.clone();
    rig.filler(&host);
    let id = ticket(&rig.store, "urgent review", &[]).id;
    rig.store
        .set_priority(id, crate::types::Priority::Urgent, "owner", Some("needed"))
        .unwrap();
    rig.store
        .append_event(id, "placed", &json!({"host": host}))
        .unwrap();
    let who = holder(&host);
    let lease = Duration::from_secs(30000);
    rig.store.claim(id, &who, lease).unwrap();
    let run = rig.store.start_run(id, &host).unwrap();
    let job = rig.store.new_job(run, id, JobKind::Verify).unwrap();
    rig.store
        .order_review(&job.key, &crate::types::CommitSha("head".into()))
        .unwrap();
    rig.store.record_slot_wait(id, &job.key, "full").unwrap();
    rig.store
        .begin_slot_wait(crate::store::Held {
            ticket: id,
            holder: &who,
            lease,
        })
        .unwrap();
    let review = rig.shared.slots(crate::store::REVIEW_WORKER);
    review.set_cap(1);
    review.set_clock(Arc::new(PauseDuringKeep(rig.shared.clone())));
    let result = admission(
        &rig.store,
        &rig.dispatcher.config,
        &*rig.lanes,
        &rig.shared,
        id,
        Some(&host),
        &mut Medians::new(),
    )
    .unwrap();
    assert!(matches!(result, Err(Refusal::Paused)));
    assert!(
        review.kept().is_none(),
        "a refused pass must not keep the review build slot"
    );
}

const WAIT: u64 = 1800;

pub(super) struct Rig {
    dispatcher: Dispatcher,
    pub(super) store: Store,
    clock: Arc<FakeClock>,
    pub(super) shared: Arc<Shared>,
    pub(super) lanes: Arc<Moves>,
    /// The host the waiting ticket is placed on, and the other one.
    pub(super) from: String,
    to: String,
    _dir: TempDir,
}

/// Two hosts of one lane each; `edit` changes the config first.
pub(super) fn rig(name: &str, edit: impl FnOnce(&mut Config)) -> Rig {
    let (config, dir, from) = two_hosts(name);
    let mut config = one_build_entry(config, 1);
    let to = "fit-host".to_string();
    config.hosts.get_mut(&to).unwrap().lanes = 1;
    edit(&mut config);
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let lanes = Arc::new(Moves {
        database: config.database.clone(),
        clock: clock.clone(),
        service: config.service.host.clone(),
        ran_on: Mutex::new(Vec::new()),
        kept: Mutex::new(Vec::new()),
        removed: Mutex::new(Vec::new()),
        job_cap: Mutex::new(Vec::new()),
        on_pass: Mutex::new(None),
        started: Mutex::new(Vec::new()),
    });
    let shared = Arc::new(Shared::new(4));
    let dispatcher = Dispatcher::new(config, clock.clone(), lanes.clone(), shared.clone()).unwrap();
    Rig {
        dispatcher,
        store,
        clock,
        shared,
        lanes,
        from,
        to,
        _dir: dir,
    }
}

impl Rig {
    pub(super) fn tick(&mut self) {
        self.dispatcher.tick().unwrap();
        self.dispatcher.settle();
    }

    /// yardd restarts: what it held in memory is gone, the record stays.
    pub(super) fn restart(&mut self) {
        self.shared = Arc::new(Shared::new(4));
        let config = self.dispatcher.config.clone();
        let lanes = self.lanes.clone();
        let shared = self.shared.clone();
        self.dispatcher = Dispatcher::new(config, self.clock.clone(), lanes, shared).unwrap();
    }

    /// `id`'s next pass is not due for an hour.
    pub(super) fn not_due(&self, id: TicketId) {
        let due = self.clock.monotonic() + Duration::from_secs(3600);
        self.shared.lock().not_before.insert(id, due);
    }

    fn advance(&self, secs: u64) {
        self.clock.advance(Duration::from_secs(secs));
    }

    /// A ticket claimed on `host`, holding its lane.
    pub(super) fn filler(&self, host: &str) -> TicketId {
        let id = ticket(&self.store, "filler", &[]).id;
        self.store
            .claim(id, &holder(host), Duration::from_secs(3600))
            .unwrap();
        id
    }

    /// `id`, placed and claimed on `host`, parked and unparked there: it
    /// waits for a lane on `host`.
    fn unparked_on(&self, id: TicketId, host: &str) {
        self.store
            .append_event(id, PLACED, &json!({ "host": host }))
            .unwrap();
        if !self.store.is_claimed(id).unwrap() {
            self.store
                .claim(id, &holder(host), Duration::from_secs(3600))
                .unwrap();
        }
        let park = json!({"reason": "nothing_built", "step": "build", "seen": "", "logs": []});
        self.store.append_event(id, "parked", &park).unwrap();
        self.store
            .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
            .unwrap();
    }

    /// A ticket waiting for the lane a filler holds on the first host, its
    /// `lane_cap` row open from the first tick.
    fn waiting(&mut self) -> TicketId {
        self.filler(&self.from.clone());
        let id = ticket(&self.store, "waits", &[]).id;
        self.unparked_on(id, &self.from.clone());
        self.tick();
        let open = self.store.open_wait(id).unwrap().expect("a wait row");
        assert_eq!(open.reason, "lane_cap", "{open:?}");
        assert_eq!(open.cause.as_deref(), Some("placed"), "{open:?}");
        assert_eq!(open.host.as_deref(), Some(self.from.as_str()), "{open:?}");
        id
    }

    fn moves(&self, id: TicketId) -> Vec<serde_json::Value> {
        self.store
            .events(id)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == PLACEMENT_MOVED)
            .map(|event| event.payload)
            .collect()
    }

    pub(super) fn ran_on(&self, id: TicketId) -> Vec<String> {
        let ran = self.lanes.ran_on.lock().unwrap();
        ran.iter()
            .filter(|(ran, _)| *ran == id)
            .map(|(_, host)| host.clone())
            .collect()
    }
}

/// After the wait, the ticket moves to the free host with no mark, every
/// claim released, is claimed and run there the same tick, the old host
/// is told to remove its worktree, and the topic gets the line.
#[test]
fn a_ticket_moves_to_a_free_host_after_the_wait() {
    let mut rig = rig("move-after-wait", |_| {});
    let id = rig.waiting();
    rig.advance(WAIT);
    rig.tick();

    let moves = rig.moves(id);
    assert_eq!(moves.len(), 1, "{moves:?}");
    assert_eq!(moves[0]["from"], rig.from.as_str());
    assert_eq!(moves[0]["to"], rig.to.as_str());
    assert_eq!(moves[0]["by"], "yardd");
    assert_eq!(moves[0]["why"], "lane_wait");
    assert_eq!(moves[0]["saved"], "none");
    assert_eq!(rig.store.ticket(id).unwrap().host_mark, None, "no mark");
    assert_eq!(rig.ran_on(id), [rig.to.clone()], "run on the new host");
    assert_eq!(rig.store.held_by(&holder(&rig.to)).unwrap(), [id]);
    assert!(!rig.store.held_by(&holder(&rig.from)).unwrap().contains(&id));
    assert_eq!(*rig.lanes.removed.lock().unwrap(), [(rig.from.clone(), id)]);
    // The move is its event alone, no post (t-697): only the park's
    // notice to its taker is on the board.
    let posts = rig.store.posts_since(Timestamp(0)).unwrap();
    assert!(
        !posts
            .iter()
            .any(|post| post.ticket == Some(id) && post.body.contains("Moved from")),
        "{posts:?}"
    );
}

/// An active build-slot wait belongs to the timed-out job's host and
/// worktree, even if a lane-cap row has replaced its displayed wait.
#[test]
fn an_active_build_slot_wait_is_not_relocated_by_a_lane_wait() {
    let mut rig = rig("move-slot-wait", |_| {});
    let id = rig.waiting();
    let from = rig.from.clone();
    let who = holder(&from);
    let held = crate::store::Held {
        ticket: id,
        holder: &who,
        lease: Duration::from_secs(3600),
    };
    rig.store
        .record_slot_wait(id, "timed-out-job", "full")
        .unwrap();
    rig.store.begin_slot_wait(held).unwrap();
    rig.advance(WAIT);
    rig.tick();
    assert!(
        rig.moves(id).is_empty(),
        "an active slot wait must retain its host"
    );
    assert!(rig.ran_on(id).is_empty());
    assert!(rig.store.held_by(&who).unwrap().contains(&id));
    let open = rig.store.open_wait(id).unwrap().unwrap();
    assert_eq!(open.reason, "lane_cap");
    assert_eq!(open.cause.as_deref(), Some("placed"));

    // Completed waits keep their consecutive count but no longer pin a
    // ticket against ordinary lane-wait moves.
    rig.store.resume_slot_wait(held).unwrap();
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1);
    assert_eq!(rig.ran_on(id), [rig.to.clone()]);
}

/// A ticket waiting for a build slot whose host has no lane for it is held no
/// freed slot: the next build has it at once (worker.md section 6, t-2493).
#[test]
fn a_freed_build_slot_passes_a_waiting_ticket_with_no_lane() {
    let mut rig = rig("slot-wait-no-lane", |_| {});
    let id = rig.waiting();
    let slots = rig.shared.slots(&rig.from);
    slots.set_cap(1);
    slots.reserve("x", None);
    let need = |ticket| crate::service::gate::Need {
        ticket: Some(ticket),
        retry_secs: 60,
        ..Default::default()
    };
    assert!(!slots.keep_for(id, &need(id)));
    slots.end_pass(id);
    slots.free_key("x");
    let next = || slots.take("next", Duration::ZERO, &need(TicketId(99)));
    assert!(next().is_err(), "held for the ticket until the tick");
    // Its next pass is not due yet, so only the lane is in its way.
    let due = rig.clock.monotonic() + Duration::from_secs(60);
    rig.shared.lock().not_before.insert(id, due);
    rig.tick();
    assert_eq!(next(), Ok(1));
}

/// Before the wait is long enough, the ticket stays.
#[test]
fn no_move_before_the_wait() {
    let mut rig = rig("move-before-wait", |_| {});
    let id = rig.waiting();
    rig.advance(WAIT - 1);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
    assert_eq!(rig.ran_on(id), Vec::<String>::new());
}

/// A host mark is a role's choice: a marked ticket is never moved.
#[test]
fn a_marked_ticket_is_not_moved() {
    let mut rig = rig("move-marked", |_| {});
    let id = rig.waiting();
    let from = rig.from.clone();
    rig.store
        .set_host_mark(id, Some(&from), "surveyor")
        .unwrap();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
}

/// A job ended with no save after it: the move would give work up, so the
/// ticket stays and its wait row says why.
#[test]
fn no_move_without_a_save_after_the_last_job() {
    let mut rig = rig("move-no-save", |_| {});
    let id = rig.waiting();
    let run = rig.store.start_run(id, &rig.from.clone()).unwrap();
    let job = rig.store.new_job(run, id, JobKind::Build).unwrap();
    rig.store
        .finish_job(job.id, JobState::Succeeded, "log", None)
        .unwrap();
    rig.store.end_run(run, "done").unwrap();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
    let open = rig.store.open_wait(id).unwrap().expect("still waiting");
    assert_eq!(
        open.detail.as_deref(),
        Some("not moved: no save after the last job")
    );

    // A save after the job lets the move go ahead.
    let saved = json!({"commit": "abc123", "after_job": job.id.0});
    rig.store.append_event(id, "wip.saved", &saved).unwrap();
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1);
}

/// With the other host's lane taken, the ticket keeps waiting; it moves
/// once a lane there frees.
#[test]
fn no_move_while_no_other_host_has_a_free_lane() {
    let mut rig = rig("move-no-lane", |_| {});
    let to = rig.to.clone();
    let busy = rig.filler(&to);
    let id = rig.waiting();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());

    rig.store.release_claim(busy, &holder(&to)).unwrap();
    rig.store.close_ticket(busy).unwrap();
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1);
}

/// A lane taken by the other host's own placed ticket waiting for it is
/// not free for a move.
#[test]
fn a_hosts_own_waiting_ticket_has_its_lane_first() {
    let mut rig = rig("move-own-first", |_| {});
    let to = rig.to.clone();
    let id = rig.waiting();
    // Placed there after the wait row opened, so it has not started yet.
    let own = ticket(&rig.store, "own", &[]).id;
    rig.store
        .append_event(own, PLACED, &json!({ "host": to }))
        .unwrap();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
    assert_eq!(rig.ran_on(own), [to]);
}

/// `service.lane_wait_move_secs = 0` turns the move off.
#[test]
fn zero_turns_the_move_off() {
    let mut rig = rig("move-off", |config| config.service.lane_wait_move_secs = 0);
    let id = rig.waiting();
    rig.advance(WAIT * 10);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
}

/// A moved ticket that waits on its new host moves back only after a
/// second full wait there.
#[test]
fn no_bounce_before_a_second_full_wait() {
    let mut rig = rig("move-bounce", |_| {});
    let id = rig.waiting();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1);

    // It parks on the new host, a filler takes that lane, the first
    // host's lane frees, and it waits on the new host.
    let (from, to) = (rig.from.clone(), rig.to.clone());
    rig.store.release_claim(id, &holder(&to)).unwrap();
    for filler in rig.store.held_by(&holder(&from)).unwrap() {
        rig.store.release_claim(filler, &holder(&from)).unwrap();
        rig.store.close_ticket(filler).unwrap();
    }
    rig.filler(&to);
    rig.store
        .claim(id, &holder(&to), Duration::from_secs(3600))
        .unwrap();
    let park = json!({"reason": "nothing_built", "step": "build", "seen": "", "logs": []});
    rig.store.append_event(id, "parked", &park).unwrap();
    rig.store
        .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
        .unwrap();
    // The first host's lane is kept by one of its own while the row opens.
    let keep = rig.filler(&from);
    rig.tick();
    let open = rig
        .store
        .open_wait(id)
        .unwrap()
        .expect("waits on the new host");
    assert_eq!(open.host.as_deref(), Some(to.as_str()), "{open:?}");
    rig.store.release_claim(keep, &holder(&from)).unwrap();
    rig.store.close_ticket(keep).unwrap();

    rig.advance(WAIT - 1);
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1, "not before a second full wait");
    rig.advance(1);
    rig.tick();
    let moves = rig.moves(id);
    assert_eq!(moves.len(), 2, "{moves:?}");
    assert_eq!(moves[1]["to"], from.as_str());
}

/// P-4095: a host that takes only marked tickets is never a target for an
/// unmarked one; the same host taking any ticket is.
#[test]
fn an_only_marked_host_is_never_a_target() {
    let mut rig = rig("move-only-marked", |config| {
        let host = config.hosts.get_mut("fit-host").unwrap();
        host.worker_token = Some(PathBuf::from("token"));
    });
    let to = rig.to.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _peer = listener.accept().unwrap();
    let connection = Arc::new(Connection::new(&to, stream));
    let id = rig.waiting();
    let repo = rig.store.ticket(id).unwrap().repo;
    let capacity = |only_marked| Message::Capacity {
        lanes: Some(1),
        builds: Some(1),
        jobs: None,
        repos: vec![repo.clone()],
        only_marked,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    };
    connection.receive(capacity(true));
    assert!(rig.shared.workers.insert(connection.clone()));
    rig.shared
        .slots(&to)
        .set_gauges(Some(crate::gauges::Gauges::default()));
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());

    connection.receive(capacity(false));
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1, "the same host takes it once open");
}

/// Each move takes its target lane once: two waiting tickets and two free
/// lanes on the other host, both move in the one tick.
#[test]
fn every_eligible_ticket_moves_in_one_tick_to_the_lanes_that_are_free() {
    let mut rig = rig("move-two", |config| {
        config.hosts.get_mut("fit-host").unwrap().lanes = 2;
    });
    let first = rig.waiting();
    let second = rig.waiting();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(first).len(), 1);
    assert_eq!(rig.moves(second).len(), 1);
    assert_eq!(rig.ran_on(first), [rig.to.clone()]);
    assert_eq!(rig.ran_on(second), [rig.to.clone()]);
}

/// A third waiting ticket finds no lane once two moved there.
#[test]
fn moves_stop_when_the_target_lanes_are_taken() {
    let mut rig = rig("move-three", |config| {
        config.hosts.get_mut("fit-host").unwrap().lanes = 2;
    });
    let ids = [rig.waiting(), rig.waiting(), rig.waiting()];
    rig.advance(WAIT);
    rig.tick();
    let moved = ids.iter().filter(|id| !rig.moves(**id).is_empty()).count();
    assert_eq!(moved, 2);
}

/// The other host's own placed tickets reserve only the lanes admission
/// would give them: a repo ceiling of 1 leaves a lane free for a ticket of
/// another repo, though two of the first repo are placed there.
#[test]
fn a_repo_ceiling_limits_the_lanes_a_hosts_own_tickets_reserve() {
    let mut rig = rig("move-ceiling", |config| {
        config.hosts.get_mut("fit-host").unwrap().lanes = 2;
        let mut other = config.repos["example/widgets"].clone();
        other.lanes = Some(1);
        config.repos.insert("example/other".to_string(), other);
    });
    let to = rig.to.clone();
    let id = rig.waiting();
    let mut own = Vec::new();
    for title in ["own-1", "own-2"] {
        let mut new = crate::store::testing::new_ticket(title, &[]);
        new.repo = "example/other".to_string();
        let own_id = rig.store.new_ticket(&new).unwrap().id;
        rig.store
            .append_event(own_id, PLACED, &json!({ "host": to }))
            .unwrap();
        own.push(own_id);
    }
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1, "a lane was free for it");
    assert_eq!(rig.ran_on(id), std::slice::from_ref(&to));
    let ran = own.iter().filter(|o| !rig.ran_on(**o).is_empty()).count();
    assert_eq!(ran, 1, "the ceiling lets one of the other repo run");
}

/// A placed ticket on the other host that backs off cannot run this tick,
/// so it does not hold the lane against a move.
#[test]
fn a_ticket_in_backoff_does_not_reserve_its_hosts_lane() {
    let mut rig = rig("move-backoff-target", |_| {});
    let to = rig.to.clone();
    let id = rig.waiting();
    let own = ticket(&rig.store, "own", &[]).id;
    rig.store
        .append_event(own, PLACED, &json!({ "host": to }))
        .unwrap();
    rig.advance(WAIT);
    let later = rig.clock.monotonic() + Duration::from_secs(600);
    rig.shared.lock().not_before.insert(own, later);
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1);
    assert_eq!(rig.ran_on(id), [to]);
    assert_eq!(rig.ran_on(own), Vec::<String>::new());
}

/// A spare lane next to a sweep of the same repo is no target: admission
/// would refuse the ticket there, and the move would give its worktree up
/// for nothing.
#[test]
fn a_spare_lane_beside_a_conflicting_sweep_is_no_target() {
    let mut rig = rig("move-sweep", |config| {
        config.hosts.get_mut("fit-host").unwrap().lanes = 2;
    });
    let to = rig.to.clone();
    let mut new = crate::store::testing::new_ticket("sweep", &[]);
    new.kind = crate::store::TicketKind::Sweep;
    let sweep = rig.store.new_ticket(&new).unwrap().id;
    rig.store
        .claim(sweep, &holder(&to), Duration::from_secs(3600))
        .unwrap();
    let id = rig.waiting();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
    assert!(rig.lanes.removed.lock().unwrap().is_empty());
}

/// The save check does not wait for a target: with every other lane taken
/// the row still says why the ticket would not move.
#[test]
fn the_no_save_detail_shows_with_no_free_host() {
    let mut rig = rig("move-no-save-no-host", |_| {});
    let to = rig.to.clone();
    rig.filler(&to);
    let id = rig.waiting();
    let run = rig.store.start_run(id, &rig.from.clone()).unwrap();
    let job = rig.store.new_job(run, id, JobKind::Build).unwrap();
    rig.store
        .finish_job(job.id, JobState::Succeeded, "log", None)
        .unwrap();
    rig.store.end_run(run, "done").unwrap();
    rig.advance(WAIT);
    rig.tick();
    let open = rig.store.open_wait(id).unwrap().expect("still waiting");
    assert_eq!(
        open.detail.as_deref(),
        Some("not moved: no save after the last job")
    );
}

/// No move while launching is paused: the ticket would not start on the new
/// host, and its old worktree would be gone.
#[test]
fn no_move_while_launching_is_paused() {
    let mut rig = rig("move-paused", |_| {});
    let id = rig.waiting();
    rig.advance(WAIT);
    rig.shared.lock().paused = true;
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
    assert!(rig.lanes.removed.lock().unwrap().is_empty());
    // The pause replaced its wait row, so it waits a full wait again.
    rig.shared.lock().paused = false;
    rig.tick();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1);
    assert_eq!(rig.ran_on(id), [rig.to.clone()]);
}

/// A ticket backing off after a failed pass would not start on the new
/// host this tick, so it stays until the backoff ends.
#[test]
fn a_ticket_in_backoff_is_not_moved() {
    let mut rig = rig("move-backoff", |_| {});
    let id = rig.waiting();
    rig.advance(WAIT);
    let later = rig.clock.monotonic() + Duration::from_secs(600);
    rig.shared.lock().not_before.insert(id, later);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
    assert!(rig.lanes.removed.lock().unwrap().is_empty());
    rig.shared.lock().not_before.remove(&id);
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1);
}

/// worker.md section 5: a move is from a host that is up, never because it
/// is down. A wait row recorded while the host was connected does not move
/// the ticket once its worker has gone.
#[test]
fn a_ticket_is_not_moved_from_a_host_that_is_down() {
    let mut rig = rig("move-from-down", |config| {
        let host = config.hosts.get_mut("fit-host").unwrap();
        host.worker_token = None;
        let service = config.service.host.clone();
        config.hosts.get_mut(&service).unwrap().worker_token = Some(PathBuf::from("token"));
    });
    let from = rig.from.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _peer = listener.accept().unwrap();
    let connection = Arc::new(Connection::new(&from, stream));
    connection.receive(Message::Capacity {
        lanes: Some(1),
        builds: Some(1),
        jobs: None,
        repos: vec!["example/widgets".to_string()],
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    });
    assert!(rig.shared.workers.insert(connection.clone()));
    rig.shared
        .slots(&from)
        .set_gauges(Some(crate::gauges::Gauges::default()));
    let id = rig.waiting();

    rig.advance(WAIT);
    assert!(rig.shared.workers.remove(&connection));
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
    assert!(rig.lanes.removed.lock().unwrap().is_empty());
}

/// t-820 (D-820-1): a connected host with a free lane that serves none of
/// the repos with ready tickets opens `host:<name>:serves_none` after 10
/// minutes.
#[test]
fn a_connected_host_serving_no_ready_repo_opens_serves_none() {
    // A host serves by its worker's `capacity` only when it is a worker's
    // host: one with a `worker_token`. The in-process host is full, as it
    // was when tickets waited: with a free lane it takes the ticket, which
    // is then not ready.
    let mut rig = rig("serves-none", |config| {
        let host = config.hosts.get_mut("fit-host").unwrap();
        host.worker_token = Some(PathBuf::from("token"));
    });
    rig.filler(&rig.from.clone());
    let to = rig.to.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _peer = listener.accept().unwrap();
    let connection = Arc::new(Connection::new(&to, stream));
    connection.receive(Message::Capacity {
        lanes: Some(1),
        builds: Some(1),
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    });
    assert!(rig.shared.workers.insert(connection));
    rig.shared
        .slots(&to)
        .set_gauges(Some(crate::gauges::Gauges::default()));
    ticket(&rig.store, "ready", &[]);
    rig.tick();
    rig.advance(601);
    rig.tick();
    let name = format!("host:{to}:serves_none");
    let open = rig.store.open_conditions().unwrap();
    assert!(open.iter().any(|c| c.name == name), "no {name} in {open:?}");
}

/// A worker's host connected to the rig, its first host full, and a ready
/// ticket waiting: what `capacity` lists is what the host serves.
struct Serving {
    rig: Rig,
    connection: Arc<Connection>,
    repo: String,
    _peer: (TcpStream, std::net::SocketAddr),
}

fn serving(name: &str, only_marked: bool) -> Serving {
    let rig = rig(name, |config| {
        let host = config.hosts.get_mut("fit-host").unwrap();
        host.worker_token = Some(PathBuf::from("token"));
    });
    rig.filler(&rig.from.clone());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let peer = listener.accept().unwrap();
    let connection = Arc::new(Connection::new(&rig.to, stream));
    let repo = ticket(&rig.store, "ready", &[]).repo;
    let serving = Serving {
        rig,
        connection,
        repo,
        _peer: peer,
    };
    serving.capacity(Vec::new(), only_marked);
    assert!(
        serving
            .rig
            .shared
            .workers
            .insert(serving.connection.clone())
    );
    serving
        .rig
        .shared
        .slots(&serving.rig.to)
        .set_gauges(Some(crate::gauges::Gauges::default()));
    serving
}

impl Serving {
    fn capacity(&self, repos: Vec<String>, only_marked: bool) {
        self.connection.receive(Message::Capacity {
            lanes: Some(1),
            builds: Some(1),
            jobs: None,
            repos,
            only_marked,
            refuse_harness: Vec::new(),
            check_env: Vec::new(),
            test_threads: None,
            os: None,
            split: false,
        });
    }

    fn condition(&self) -> Option<crate::store::OpenCondition> {
        let name = format!("host:{}:serves_none", self.rig.to);
        let open = self.rig.store.open_conditions().unwrap();
        open.into_iter().find(|c| c.name == name)
    }

    /// yardd's posts to the configured host-alert role.
    fn alerts(&self) -> Vec<crate::store::Post> {
        let posts = self.rig.store.posts_since(Timestamp(0)).unwrap();
        posts
            .into_iter()
            .filter(|p| {
                p.sender == "yardd" && p.addressee == self.rig.dispatcher.config.alerts.host.first()
            })
            .collect()
    }
}

/// D-820-1: 10 minutes after the host connects with a free lane and no
/// clone, the condition opens with one alert naming the host, the repo and
/// the reason; a second pass while it is open sends nothing; at 9 minutes
/// nothing had opened.
#[test]
fn serves_none_opens_at_ten_minutes_with_one_alert() {
    let mut s = serving("serves-none-alert", false);
    s.rig.tick();
    s.rig.advance(9 * 60);
    s.rig.tick();
    assert!(s.condition().is_none(), "open at 9 minutes");
    assert!(s.alerts().is_empty(), "{:?}", s.alerts());

    s.rig.advance(60);
    s.rig.tick();
    let open = s.condition().expect("open at 10 minutes");
    let detail = format!("Serves none of {} (no clone)", s.repo);
    assert_eq!(open.detail.as_deref(), Some(detail.as_str()));
    let alerts = s.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert_eq!(alerts[0].kind, crate::store::PostKind::Alert);
    let whole = format!(
        "{}\n{}",
        alerts[0].body,
        alerts[0].detail.clone().unwrap_or_default()
    );
    assert!(alerts[0].body.contains(&s.rig.to), "{}", alerts[0].body);
    assert!(whole.contains(&detail), "{whole}");
    // `yard status` names it on the host's line, with what the host serves.
    let clock: Arc<dyn crate::ports::clock::Clock> = s.rig.clock.clone();
    let (value, text) =
        crate::service::server::status(&s.rig.dispatcher.config, &clock, &s.rig.shared).unwrap();
    let line = format!("; serves none; only_marked false; {detail}");
    assert!(text.contains(&line), "{text}");
    let host = value["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["name"] == s.rig.to.as_str());
    let host = host.expect("the host in yard status");
    assert_eq!(host["serves"], json!({"repos": [], "only_marked": false}));
    assert_eq!(host["serves_none"], json!(detail));

    s.rig.advance(WAIT);
    s.rig.tick();
    assert!(s.condition().is_some());
    assert_eq!(s.alerts().len(), 1, "a second pass sends nothing");
}

/// D-820-1: cloning the repo closes the condition on the next scan, with
/// nothing posted, and the host takes the ticket.
#[test]
fn a_clone_closes_serves_none_with_nothing_posted() {
    let mut s = serving("serves-none-clone", false);
    s.rig.tick();
    s.rig.advance(600);
    s.rig.tick();
    assert!(s.condition().is_some());
    let posts = s.rig.store.posts_since(Timestamp(0)).unwrap().len();

    s.capacity(vec![s.repo.clone()], false);
    s.rig.tick();
    assert!(s.condition().is_none(), "closed once it serves the repo");
    let ran = s.rig.lanes.ran_on.lock().unwrap().clone();
    assert!(ran.iter().any(|(_, host)| *host == s.rig.to), "{ran:?}");
    let after = s.rig.store.posts_since(Timestamp(0)).unwrap();
    assert_eq!(after.len(), posts, "nothing posted on close: {after:?}");
}

/// D-820-1: an `only_marked` host with the clone serves no unmarked
/// ticket, and says so; with no free lane it closes, and opens again with
/// one more alert 10 minutes after a lane is free; disconnected, it closes.
#[test]
fn serves_none_names_only_marked_and_reopens_with_one_more_alert() {
    let mut s = serving("serves-none-marked", true);
    s.capacity(vec![s.repo.clone()], true);
    s.rig.tick();
    s.rig.advance(600);
    s.rig.tick();
    let open = s.condition().expect("open");
    let detail = format!("Serves none of {} (only_marked)", s.repo);
    assert_eq!(open.detail.as_deref(), Some(detail.as_str()));
    assert_eq!(s.alerts().len(), 1);

    let to = s.rig.to.clone();
    let filler = s.rig.filler(&to);
    s.rig.tick();
    assert!(s.condition().is_none(), "closed with no free lane");

    s.rig.store.release_claim(filler, &holder(&to)).unwrap();
    s.rig.tick();
    s.rig.advance(9 * 60);
    s.rig.tick();
    assert!(s.condition().is_none(), "a new 10 minutes");
    s.rig.advance(60);
    s.rig.tick();
    assert!(s.condition().is_some(), "open again");
    assert_eq!(s.alerts().len(), 2, "one more alert: {:?}", s.alerts());

    assert!(s.rig.shared.workers.remove(&s.connection));
    s.rig.tick();
    assert!(s.condition().is_none(), "closed once disconnected");
    assert_eq!(s.alerts().len(), 2, "nothing posted on close");
}

/// A ready ticket marked for another host still names its repo: a host with
/// a free lane and no clone of it serves none of the repos with ready
/// tickets, so the condition opens and the alert names the repo.
#[test]
fn serves_none_counts_a_repo_whose_only_ticket_is_marked_for_another_host() {
    let mut s = serving("serves-none-other-mark", false);
    let from = s.rig.from.clone();
    let ready = s.rig.store.ready_ordered().unwrap();
    let id = ready[0].0.id;
    s.rig.store.set_host_mark(id, Some(&from), "admin").unwrap();
    s.rig.tick();
    s.rig.advance(600);
    s.rig.tick();
    let open = s.condition().expect("open");
    let detail = format!("Serves none of {} (no clone)", s.repo);
    assert_eq!(open.detail.as_deref(), Some(detail.as_str()));
    assert_eq!(s.alerts().len(), 1);
    // A clone of it closes the condition, whoever the ticket is marked for.
    s.capacity(vec![s.repo.clone()], false);
    s.rig.tick();
    assert!(s.condition().is_none());
}

impl Rig {
    /// A ticket placed on the first host whose pass ends waiting for a job
    /// slot there, its `job_cap` row open from the first tick.
    fn job_cap_waiting(&mut self) -> TicketId {
        self.fill_job_slots(&self.from.clone());
        let id = ticket(&self.store, "waits", &[]).id;
        self.lanes.job_cap.lock().unwrap().push(id);
        self.unparked_on(id, &self.from.clone());
        self.tick();
        let open = self.store.open_wait(id).unwrap().expect("a wait row");
        assert_eq!(open.reason, "job_cap", "{open:?}");
        assert_eq!(open.cause.as_deref(), Some("placed"), "{open:?}");
        id
    }
}

/// t-1009: under `lane_wait_move_secs`, a ticket waiting for a job slot
/// stays on its host.
#[test]
fn a_job_cap_wait_under_the_threshold_stays() {
    let mut rig = rig("move-job-cap-early", |_| {});
    let id = rig.job_cap_waiting();
    rig.advance(WAIT - 1);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
}

/// t-1009: a marked ticket waiting for a job slot is never moved.
#[test]
fn a_marked_ticket_waiting_on_a_job_cap_stays() {
    let mut rig = rig("move-job-cap-marked", |_| {});
    let id = rig.job_cap_waiting();
    let from = rig.from.clone();
    rig.store
        .set_host_mark(id, Some(&from), "surveyor")
        .unwrap();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
}

/// t-1009: a host with a free lane but every job slot taken is no target.
#[test]
fn a_host_with_no_free_job_slot_is_not_chosen() {
    let mut rig = rig("move-job-cap-full-target", |_| {});
    let id = rig.job_cap_waiting();
    let to = rig.to.clone();
    rig.store.set_job_cap(&to, 1).unwrap();
    let ask = crate::service::gate::JobAsk {
        ticket: None,
        repo: "other".to_string(),
        fix: false,
    };
    rig.shared.slots(&to).reserve_job("held", None, ask);
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
    assert_eq!(
        rig.shared.slots(&to).jobs_in_use(),
        1,
        "the slot stayed taken"
    );
}

impl Rig {
    /// Every job slot of `host` taken, its job cap one.
    fn fill_job_slots(&self, host: &str) {
        self.store.set_job_cap(host, 1).unwrap();
        let ask = crate::service::gate::JobAsk {
            ticket: None,
            repo: "other".to_string(),
            fix: false,
        };
        self.shared.slots(host).reserve_job("held", None, ask);
    }
}

/// t-1009: a placed ticket whose next job waits for a job slot on a full
/// host, past `lane_wait_move_secs`, moves to a host with a free lane and
/// job slot, and its next job starts there.
#[test]
fn a_ticket_waiting_on_a_full_job_cap_moves_to_a_free_host() {
    let mut rig = rig("move-job-cap", |_| {});
    let from = rig.from.clone();
    let id = rig.job_cap_waiting();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1, "moved to the idle host");
    let started = rig.lanes.started.lock().unwrap().clone();
    assert_eq!(started, [(id, rig.to.clone())], "its job took a slot there");
    assert_eq!(rig.shared.slots(&rig.to).jobs_in_use(), 1);
    assert_eq!(rig.shared.slots(&from).jobs_in_use(), 1, "only the filler");
}

/// t-1009: two due tickets and one free job slot on the target: the first
/// takes the slot, the second stays though the target has a lane for it.
#[test]
fn moves_stop_when_the_target_job_slots_are_taken() {
    let mut rig = rig("move-job-slots", |config| {
        config.hosts.get_mut("fit-host").unwrap().lanes = 2;
    });
    let to = rig.to.clone();
    rig.store.set_job_cap(&to, 1).unwrap();
    let first = rig.job_cap_waiting();
    let second = rig.job_cap_waiting();
    rig.advance(WAIT);
    rig.tick();
    let moved = [first, second]
        .iter()
        .filter(|id| !rig.moves(**id).is_empty())
        .count();
    assert_eq!(moved, 1, "one job slot, one move");
    assert_eq!(rig.moves(first).len(), 1, "the one that waited longest");
}

/// One build waits behind the one slot of `host`.
fn queue_a_build(rig: &Rig, host: &str) {
    let slots = rig.shared.slots(host);
    slots.set_cap(1);
    slots.reserve("busy", None);
    let need = crate::service::gate::Need {
        ticket: Some(TicketId(99)),
        ..Default::default()
    };
    assert!(slots.take("queued", Duration::ZERO, &need).is_err());
}

/// t-2804: two hours of slot wait move an unmarked ticket to the shorter
/// queue with its age, and it does not move back inside two hours.
#[test]
fn a_two_hour_slot_wait_moves_once_in_two_hours() {
    let mut rig = slot_wait_rig("slot-move", 1);
    let id = start_slot_wait(&rig);
    rig.advance(7200);
    rig.tick();
    let moves = rig.moves(id);
    assert_eq!(moves.len(), 1, "{moves:?}");
    assert_eq!(moves[0]["why"], "slot_wait");
    assert_eq!(rig.ran_on(id), [rig.to.clone()]);
    let age = |host: &str| rig.shared.slots(host).ticket_wait_age(id);
    assert!(age(&rig.to).unwrap() >= Duration::from_secs(7200));
    assert_eq!(age(&rig.from), None);
    let since = rig.store.slot_wait(id).unwrap().unwrap().since_ms;
    assert_eq!(since, Some(rig.store.now().0 - 7_200_000));

    // Its new host's queue is now the longer one.
    queue_a_build(&rig, &rig.to.clone());
    rig.advance(7140);
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1);
    rig.advance(60);
    rig.tick();
    assert_eq!(rig.moves(id).len(), 2);
}

/// Queues rank by builds waiting per slot: 3 on 5 slots is shorter than 2
/// on 1, though more builds wait there.
#[test]
fn a_slot_wait_moves_to_more_waiters_on_far_more_slots() {
    let mut rig = slot_wait_rig_with("slot-per-slot", 1, |config| {
        config.hosts.get_mut("fit-host").unwrap().builds = 5;
    });
    let id = start_slot_wait(&rig);
    for (host, builds, waiters) in [(rig.from.clone(), 1, 90..91), (rig.to.clone(), 5, 92..95)] {
        let caps = crate::store::Caps { lanes: 1, builds };
        rig.store.set_caps(&host, caps).unwrap();
        let slots = rig.shared.slots(&host);
        slots.set_cap(1);
        slots.reserve("busy", None);
        for waiter in waiters {
            let need = crate::service::gate::Need {
                ticket: Some(TicketId(waiter)),
                ..Default::default()
            };
            let key = format!("queued-{waiter}");
            assert!(slots.take(&key, Duration::ZERO, &need).is_err());
        }
        // The queue divides by the host's build cap.
        slots.set_cap(builds);
    }
    rig.advance(7200);
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1);
}

/// A restart forgets the places; the next tick gives a moved ticket's back
/// with the age it carried, before it asks again.
#[test]
fn a_moved_slot_wait_keeps_its_place_across_a_restart() {
    let mut rig = slot_wait_rig("slot-move-restart", 1);
    let id = start_slot_wait(&rig);
    rig.advance(7200);
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1);
    rig.restart();
    rig.shared.slots(&rig.to).set_clock(rig.clock.clone());
    rig.advance(60);
    rig.tick();
    let age = rig.shared.slots(&rig.to).ticket_wait_age(id);
    assert_eq!(age, Some(Duration::from_secs(7260)));
}

#[test]
fn a_slot_wait_stays_when_marked_or_with_no_shorter_queue() {
    let mut marked = slot_wait_rig("slot-marked", 1);
    let id = start_slot_wait(&marked);
    let from = marked.from.clone();
    marked
        .store
        .set_host_mark(id, Some(&from), "surveyor")
        .unwrap();
    marked.advance(7200);
    marked.tick();
    assert!(marked.moves(id).is_empty());

    let mut busy = slot_wait_rig("slot-no-better", 1);
    let id = start_slot_wait(&busy);
    queue_a_build(&busy, &busy.to.clone());
    busy.advance(7200);
    busy.tick();
    assert!(busy.moves(id).is_empty());
}

#[test]
fn an_unsaved_slot_wait_stays_and_says_so() {
    let mut rig = slot_wait_rig("slot-no-save", 1);
    let id = start_slot_wait(&rig);
    let run = rig.store.start_run(id, &rig.from).unwrap();
    let job = rig.store.new_job(run, id, JobKind::Build).unwrap();
    rig.store
        .finish_job(job.id, JobState::Succeeded, "log", None)
        .unwrap();
    rig.store.end_run(run, "done").unwrap();
    // Its pass is not due again, and the row it left stays.
    let due = rig.clock.monotonic() + Duration::from_secs(8000);
    rig.shared.lock().not_before.insert(id, due);
    rig.tick();
    let waiting = crate::store::Waiting::new(crate::store::Reason::BuildSlot).on(&rig.from);
    assert!(rig.store.wait_set(id, &waiting).unwrap());
    rig.advance(7200);
    rig.tick();
    assert!(rig.moves(id).is_empty());
    let open = rig.store.open_wait(id).unwrap().expect("still waiting");
    assert_eq!(
        open.detail.as_deref(),
        Some("not moved: no save after the last job")
    );
}

#[test]
fn first_placement_prefers_the_shorter_build_queue() {
    let mut rig = rig("place-queue", |_| {});
    queue_a_build(&rig, &rig.from.clone());
    // A shorter queue wins even when its host has returning parked work.
    let parked = ticket(&rig.store, "parked", &[]).id;
    rig.store
        .append_event(parked, "placed", &json!({"host": rig.to}))
        .unwrap();
    rig.store
        .append_event(
            parked,
            "parked",
            &json!({"step": "build", "reason": "environment"}),
        )
        .unwrap();
    let id = ticket(&rig.store, "new", &[]).id;
    rig.tick();
    assert_eq!(rig.ran_on(id), [rig.to.clone()]);
}

/// Waits the store holds count in a host's queue though yardd, restarted,
/// remembers no place for them: neither a move nor a first placement takes
/// that host for an empty one.
#[test]
fn stored_slot_waits_count_in_a_hosts_queue() {
    let wait_on = |rig: &Rig, host: &str| {
        let id = ticket(&rig.store, "waits there", &[]).id;
        rig.store
            .append_event(id, "placed", &json!({"host": host}))
            .unwrap();
        let who = holder(host);
        let lease = Duration::from_secs(30000);
        rig.store.claim(id, &who, lease).unwrap();
        rig.store.record_slot_wait(id, "job", "full").unwrap();
        let held = crate::store::Held {
            ticket: id,
            holder: &who,
            lease,
        };
        rig.store.begin_slot_wait(held).unwrap();
        rig.not_due(id);
    };

    // Lanes to spare on both, so that only the queues decide.
    let mut moving = slot_wait_rig_with("slot-stored-move", 1, |config| {
        config.hosts.get_mut("fit-host").unwrap().lanes = 5;
    });
    let id = start_slot_wait(&moving);
    wait_on(&moving, &moving.to.clone());
    wait_on(&moving, &moving.to.clone());
    moving.restart();
    moving
        .shared
        .slots(&moving.from)
        .set_clock(moving.clock.clone());
    moving.advance(7200);
    moving.tick();
    assert!(moving.moves(id).is_empty());

    let mut placing = rig("place-stored-queue", |config| {
        config.hosts.get_mut(&config.service.host).unwrap().lanes = 9;
        config.hosts.get_mut("fit-host").unwrap().lanes = 2;
    });
    wait_on(&placing, &placing.from.clone());
    let id = ticket(&placing.store, "new", &[]).id;
    placing.tick();
    assert_eq!(placing.ran_on(id), [placing.to.clone()]);
}
