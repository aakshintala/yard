//! Placement protection prevents ordinary jobs delaying host-only work.
use super::*;
use crate::StoreConfig;

fn waiting_rig(name: &str) -> Rig {
    let rig = mac_and_rh2(name);
    rig.store.start_yardd_run().unwrap();
    rig.store.yardd_ticked().unwrap();
    rig
}

#[test]
fn own_work_keeps_ordinary_placement_off_until_the_work_ends() {
    for labelled in [false, true] {
        for reason in [
            None,
            Some(Reason::LaneCap),
            Some(Reason::JobCap),
            Some(Reason::BuildSlot),
        ] {
            let rig = waiting_rig("own-placement");
            rig.fill("rh2");
            let plain = rig.ticket(&[]);
            let own = rig.ticket(if labelled { &[LABEL] } else { &[] });
            if !labelled {
                rig.store
                    .set_host_mark(own.id, Some("mac"), "owner")
                    .unwrap();
            }
            if let Some(reason) = reason {
                rig.store
                    .claim(own.id, &holder("mac"), Duration::from_secs(3600))
                    .unwrap();
                rig.store
                    .wait_set(own.id, &Waiting::new(reason).on("mac"))
                    .unwrap();
            }
            let wait = rig.place(&plain).unwrap_err();
            assert_eq!(wait.reason(), Reason::Host);
            assert_eq!(
                wait.waiting(false).detail.as_deref(),
                Some("ordinary work waits: mac has host-specific work of equal or higher priority")
            );
            rig.store
                .append_event(own.id, "parked", &serde_json::json!({}))
                .unwrap();
            assert_eq!(rig.place(&plain), Ok("mac".to_string()));
        }
    }
}

#[test]
fn excluded_own_work_does_not_keep_ordinary_work_off() {
    for exclusion in [
        "parked",
        "held",
        "blocked",
        "ci",
        "ci_queued",
        "merge",
        "merge_lock",
        "main_red",
        "low",
    ] {
        let rig = waiting_rig("own-excluded");
        rig.fill("rh2");
        let plain = rig.ticket(&[]);
        let own = rig.ticket(&[LABEL]);
        match exclusion {
            "parked" => {
                rig.store
                    .append_event(own.id, "parked", &serde_json::json!({}))
                    .unwrap();
            }
            "held" => {
                rig.store
                    .hold(own.id, &crate::store::Hold::Sighting)
                    .unwrap();
            }
            "blocked" => {
                let blocker = rig.ticket(&[]);
                rig.store.block(own.id, blocker.id).unwrap();
            }
            "low" => {
                rig.store
                    .set_priority(own.id, crate::types::Priority::Low, "owner", None)
                    .unwrap();
            }
            _ => {
                let reason = match exclusion {
                    "ci" => Reason::Ci,
                    "ci_queued" => Reason::CiQueued,
                    "merge" => Reason::Merge,
                    "main_red" => Reason::MainRed,
                    _ => Reason::MergeLock,
                };
                rig.store
                    .wait_set(own.id, &Waiting::new(reason).on("mac"))
                    .unwrap();
            }
        }
        assert_eq!(rig.place(&plain), Ok("mac".to_string()), "{exclusion}");
    }
}

#[test]
fn own_work_does_not_bar_urgent_work_red_main_fixes_or_existing_placement() {
    for exemption in ["urgent", "fix", "placed"] {
        let rig = mac_and_rh2("own-exempt");
        rig.fill("rh2");
        let plain = rig.ticket(&[]);
        let _own = rig.ticket(&[LABEL]);
        match exemption {
            "urgent" => {
                let dependent = rig.ticket(&[]);
                rig.store
                    .set_priority(
                        dependent.id,
                        crate::types::Priority::Urgent,
                        "owner",
                        Some("stopped work"),
                    )
                    .unwrap();
                rig.store.block(dependent.id, plain.id).unwrap();
            }
            "fix" => {
                rig.store
                    .set_fixes_main(plain.id, true, "owner", Some("fix red main"))
                    .unwrap();
                rig.shared.lock().red.insert(rig.repo.clone());
            }
            _ => {
                rig.store
                    .append_event(plain.id, PLACED, &serde_json::json!({"host":"mac"}))
                    .unwrap();
            }
        }
        assert_eq!(
            rig.place(&rig.store.ticket(plain.id).unwrap()),
            Ok("mac".to_string()),
            "{exemption}"
        );
    }
}

#[test]
fn a_running_own_job_keeps_new_ordinary_work_off() {
    let mut rig = waiting_rig("own-running");
    rig.config.hosts.get_mut("mac").unwrap().lanes = 2;
    rig.shared
        .workers
        .get("mac")
        .unwrap()
        .receive(Message::Capacity {
            lanes: Some(2),
            builds: Some(1),
            jobs: None,
            repos: vec![rig.repo.clone()],
            only_marked: false,
            refuse_harness: Vec::new(),
            check_env: Vec::new(),
            test_threads: None,
            os: Some("mac".to_string()),
            split: false,
        });
    rig.fill("rh2");
    let plain = rig.ticket(&[]);
    let own = rig.ticket(&[LABEL]);
    rig.store
        .claim(own.id, &holder("mac"), Duration::from_secs(3600))
        .unwrap();
    rig.store
        .wait_set(own.id, &Waiting::new(Reason::Merge).on("mac"))
        .unwrap();
    let slots = rig.shared.slots("mac");
    slots.set_cap(2);
    let need = crate::service::gate::Need::of(&rig.config, &rig.repo, own.id);
    slots.take("own-job", Duration::ZERO, &need).unwrap();
    assert!(rig.place(&plain).is_err());
    slots.free_key("own-job");
    assert_eq!(rig.place(&plain), Ok("mac".to_string()));
}

#[test]
fn host_checks_keep_ordinary_work_off_only_while_queued_or_running() {
    let mut rig = mac_and_rh2("own-host-check");
    let repo = rig.config.repos.get_mut(&rig.repo).unwrap();
    repo.host_for_label.clear();
    repo.host_checks.push(crate::config::HostCheck {
        name: "mac-tests".into(),
        host: "mac".into(),
        paths: Vec::new(),
        command: "true".into(),
        after: None,
    });
    rig.fill("rh2");
    let plain = rig.ticket(&[]);
    let check = rig.ticket(&[]);
    rig.store
        .append_event(check.id, PLACED, &serde_json::json!({"host":"rh2"}))
        .unwrap();
    let slots = rig.shared.slots("mac");
    slots.set_cap(1);
    slots
        .take(
            "blocker",
            Duration::ZERO,
            &crate::service::gate::Need::default(),
        )
        .unwrap();
    let need = crate::service::gate::Need {
        first: true,
        ..crate::service::gate::Need::of(&rig.config, &rig.repo, check.id)
    };
    assert!(slots.take("host-check", Duration::ZERO, &need).is_err());
    assert!(rig.place(&plain).is_err(), "queued check");
    let dispatcher = Dispatcher::new(
        rig.config.clone(),
        rig.clock.clone(),
        Arc::new(Idle),
        rig.shared.clone(),
    )
    .unwrap();
    let plan = dispatcher.plan().unwrap();
    assert_eq!(
        dispatcher.move_target(&plain, "rh2", &plan, None).unwrap(),
        None,
        "a wait move must not target the check host"
    );
    slots.free_key("blocker");
    slots.take("host-check", Duration::ZERO, &need).unwrap();
    assert!(rig.place(&plain).is_err(), "running check");
    slots.free_key("host-check");
    assert_eq!(rig.place(&plain), Ok("mac".to_string()));
    let plan = dispatcher.plan().unwrap();
    assert_eq!(
        dispatcher
            .move_target(&plain, "rh2", &plan, None)
            .unwrap()
            .as_deref(),
        Some("mac")
    );
    // Test-only halves must count even though their build slot is free.
    slots.restore_test(
        &crate::ports::job_runner::JobHandle("split".into()),
        "split",
        1,
        need.clone(),
    );
    assert!(rig.place(&plain).is_err(), "split check still running");
    slots.free_ended("split");
    // A restored promise has no `first` flag; its unfinished job identifies
    // it as a check on this host rather than ordinary work elsewhere.
    let run = rig.store.start_run(check.id, "rh2").unwrap();
    let job = rig.store.new_job(run, check.id, JobKind::Check).unwrap();
    rig.store.set_job_host(job.id, "mac").unwrap();
    let restored = crate::service::gate::Need {
        first: false,
        ..need.clone()
    };
    slots.restore_test(
        &crate::ports::job_runner::JobHandle(job.key.clone()),
        &job.key,
        1,
        restored,
    );
    assert!(rig.place(&plain).is_err(), "restored split check");
    slots.free_ended(&job.key);
    assert_eq!(rig.place(&plain), Ok("mac".to_string()));
    // A local check on this host is not a host check.
    rig.store
        .append_event(check.id, PLACED, &serde_json::json!({"host":"mac"}))
        .unwrap();
    slots.set_cap(2);
    slots.take("local-check", Duration::ZERO, &need).unwrap();
    assert_eq!(rig.place(&plain), Ok("mac".to_string()));
}

#[test]
fn placed_ticket_reaches_its_full_host_despite_other_hosts_own_work() {
    let rig = waiting_rig("own-placed-full");
    rig.fill("rh2");
    let plain = rig.ticket(&[]);
    rig.store
        .append_event(plain.id, PLACED, &serde_json::json!({"host":"rh2"}))
        .unwrap();
    let _own = rig.ticket(&[LABEL]);
    assert!(rig.place(&plain).is_ok());
    let mut dispatcher = Dispatcher::new(
        rig.config.clone(),
        rig.clock.clone(),
        Arc::new(Idle),
        rig.shared.clone(),
    )
    .unwrap();
    dispatcher.tick().unwrap();
    dispatcher.settle();
    let wait = rig.store.open_wait(plain.id).unwrap().unwrap();
    assert_eq!(wait.reason, "lane_cap");
    assert_eq!(wait.host.as_deref(), Some("rh2"));
}

#[test]
fn full_or_guarded_host_does_not_report_own_work_as_the_obstacle() {
    for guarded in [false, true] {
        let rig = rig("own-unavailable", &[("mac", "mac")]);
        let plain = rig.ticket(&[]);
        let _own = rig.ticket(&[LABEL]);
        if guarded {
            rig.shared.slots("mac").set_gauges(Some(Gauges {
                cpu_pressure: Some(85),
                max_cpu_pressure: Some(40),
                ..Default::default()
            }));
            assert_eq!(rig.place(&plain).unwrap_err().reason(), Reason::Cpu);
        } else {
            rig.fill("mac");
            assert!(rig.place(&plain).is_ok());
        }
    }
}

#[test]
fn persisted_remote_host_check_waits_keep_ordinary_work_off() {
    for waiting in [
        Waiting::new(Reason::BuildSlot).on("mac"),
        Waiting::new(Reason::Merge).on("mac").cause("host_check"),
    ] {
        let mut rig = waiting_rig("own-persisted-check");
        rig.config
            .repos
            .get_mut(&rig.repo)
            .unwrap()
            .host_checks
            .push(crate::config::HostCheck {
                name: "mac-tests".into(),
                host: "mac".into(),
                paths: Vec::new(),
                command: "true".into(),
                after: None,
            });
        rig.fill("rh2");
        let plain = rig.ticket(&[]);
        let check = rig.ticket(&[]);
        rig.store
            .append_event(check.id, PLACED, &serde_json::json!({"host":"rh2"}))
            .unwrap();
        rig.store
            .claim(check.id, &holder("rh2"), Duration::from_secs(3600))
            .unwrap();
        rig.store.wait_set(check.id, &waiting).unwrap();
        assert_eq!(rig.place(&plain).unwrap_err().reason(), Reason::Host);
        rig.store
            .append_event(check.id, "parked", &serde_json::json!({}))
            .unwrap();
        assert_eq!(rig.place(&plain), Ok("mac".to_string()));
    }
}

#[test]
fn unavailable_repo_work_does_not_leave_a_lane_idle() {
    for paused in [false, true] {
        for labelled in [false, true] {
            let mut rig = waiting_rig("own-unavailable-repo");
            let other_repo = "example/other";
            rig.config
                .repos
                .insert(other_repo.to_string(), rig.config.repos[&rig.repo].clone());
            if paused {
                rig.shared
                    .workers
                    .get("mac")
                    .unwrap()
                    .receive(Message::Capacity {
                        lanes: Some(1),
                        builds: Some(1),
                        jobs: None,
                        repos: vec![rig.repo.clone(), other_repo.to_string()],
                        only_marked: false,
                        refuse_harness: Vec::new(),
                        check_env: Vec::new(),
                        test_threads: None,
                        os: Some("mac".to_string()),
                        split: false,
                    });
                rig.shared.lock().paused_repos.insert(
                    other_repo.to_string(),
                    crate::store::Pause {
                        by: "owner".into(),
                        reason: None,
                        since: Timestamp(1_000_000),
                    },
                );
            }
            rig.fill("rh2");
            let plain = rig.ticket(&[]);
            let mut new = new_ticket("other", &[]);
            new.repo = other_repo.to_string();
            let own = rig.store.new_ticket(&new).unwrap();
            if labelled {
                rig.store.label(own.id, LABEL, false).unwrap();
            } else {
                rig.store
                    .set_host_mark(own.id, Some("mac"), "owner")
                    .unwrap();
            }
            assert_eq!(
                rig.place(&plain),
                Ok("mac".to_string()),
                "paused={paused} labelled={labelled}"
            );
            let slots = rig.shared.slots("mac");
            slots.set_cap(1);
            let need = crate::service::gate::Need::of(&rig.config, other_repo, own.id);
            slots.take("running-other", Duration::ZERO, &need).unwrap();
            assert_eq!(
                rig.place(&plain).unwrap_err().reason(),
                Reason::Host,
                "running work still counts"
            );
        }
    }
}

#[test]
fn hosts_outside_the_rule_keep_taking_ordinary_work() {
    let mut rig = mac_and_rh2("own-unscoped");
    rig.config
        .repos
        .get_mut(&rig.repo)
        .unwrap()
        .host_for_label
        .clear();
    rig.fill("rh2");
    let plain = rig.ticket(&[]);
    let own = rig.ticket(&[]);
    rig.store
        .set_host_mark(own.id, Some("mac"), "owner")
        .unwrap();
    assert_eq!(rig.place(&plain), Ok("mac".to_string()));
}

/// An ordinary ticket placed on the Mac and claimed there, its one job ended
/// and saved unless `saved` is false, and a Mac ticket beside it waiting as
/// `waiting` says.
fn placed_beside(rig: &Rig, saved: bool, waiting: Option<Reason>) -> Ticket {
    let plain = rig.ticket(&[]);
    rig.store
        .append_event(plain.id, PLACED, &serde_json::json!({"host":"mac"}))
        .unwrap();
    rig.store
        .claim(plain.id, &holder("mac"), Duration::from_secs(3600))
        .unwrap();
    let run = rig.store.start_run(plain.id, "mac").unwrap();
    let job = rig.store.new_job(run, plain.id, JobKind::Build).unwrap();
    rig.store
        .finish_job(
            job.id,
            crate::ports::job_runner::JobState::Succeeded,
            "",
            None,
        )
        .unwrap();
    if saved {
        rig.store
            .append_event(
                plain.id,
                crate::store::WIP_SAVED,
                &serde_json::json!({"commit": "abc", "after_job": job.id.0}),
            )
            .unwrap();
    }
    let own = rig.ticket(&[LABEL]);
    if let Some(reason) = waiting {
        rig.store
            .wait_set(own.id, &Waiting::new(reason).on("mac"))
            .unwrap();
    }
    plain
}

/// A dispatcher whose run has ticked. Made before any wait is written: a
/// new run of `yardd` ends the rows the last one left open.
fn mover(rig: &Rig) -> Dispatcher {
    let dispatcher = Dispatcher::new(
        rig.config.clone(),
        rig.clock.clone(),
        Arc::new(Idle),
        rig.shared.clone(),
    )
    .unwrap();
    rig.store.yardd_ticked().unwrap();
    dispatcher
}

fn why_moved(rig: &Rig, id: TicketId) -> Option<String> {
    let events = rig.store.events(id).unwrap();
    let moved = events
        .iter()
        .find(|event| event.name == "placement.moved")?;
    Some(moved.payload["why"].as_str()?.to_string())
}

#[test]
fn an_ordinary_ticket_moves_off_a_host_whose_own_work_waits() {
    for reason in [Reason::LaneCap, Reason::JobCap, Reason::BuildSlot] {
        let rig = waiting_rig("own-moves");
        let mut dispatcher = mover(&rig);
        let plain = placed_beside(&rig, true, Some(reason));
        // One case holds no claim, as after an unpark.
        if reason == Reason::JobCap {
            rig.store.release_claim(plain.id, &holder("mac")).unwrap();
        }
        dispatcher.move_for_own_work().unwrap();
        assert_eq!(why_moved(&rig, plain.id).as_deref(), Some("own_work"));
        let events = rig.store.history(plain.id).unwrap();
        assert_eq!(placed(&events), Some("rh2"));
    }
}

#[test]
fn a_waiting_host_check_moves_an_ordinary_ticket() {
    // The waiting check's ticket is on rh1, so rh2 has its lane free.
    let mut rig = super::rig(
        "own-moves-check",
        &[("mac", "mac"), ("rh2", "linux"), ("rh1", "linux")],
    );
    rig.store.start_yardd_run().unwrap();
    let repo = rig.config.repos.get_mut(&rig.repo).unwrap();
    repo.host_checks.push(crate::config::HostCheck {
        name: "mac-tests".into(),
        host: "mac".into(),
        paths: Vec::new(),
        command: "true".into(),
        after: None,
    });
    let mut dispatcher = mover(&rig);
    let plain = placed_beside(&rig, true, None);
    let check = rig.ticket(&[]);
    rig.store
        .append_event(check.id, PLACED, &serde_json::json!({"host":"rh1"}))
        .unwrap();
    rig.store
        .wait_set(check.id, &Waiting::new(Reason::BuildSlot).on("mac"))
        .unwrap();
    dispatcher.move_for_own_work().unwrap();
    assert_eq!(why_moved(&rig, plain.id).as_deref(), Some("own_work"));
}

#[test]
fn no_lane_wait_delay_and_a_slot_wait_do_not_keep_a_ticket_there() {
    for review in [false, true] {
        let mut rig = waiting_rig("own-moves-slot-wait");
        rig.config.service.lane_wait_move_secs = 0;
        let mut dispatcher = mover(&rig);
        let plain = placed_beside(&rig, true, Some(Reason::LaneCap));
        let key = rig.store.jobs(plain.id).unwrap()[0].key.clone();
        if review {
            let head = crate::types::CommitSha("abc".into());
            rig.store.order_review(&key, &head).unwrap();
        }
        rig.store.record_slot_wait(plain.id, &key, "full").unwrap();
        let held = crate::store::Held {
            ticket: plain.id,
            holder: &holder("mac"),
            lease: Duration::from_secs(3600),
        };
        rig.store.begin_slot_wait(held).unwrap();
        dispatcher.move_for_own_work().unwrap();
        assert_eq!(why_moved(&rig, plain.id).as_deref(), Some("own_work"));
        let wait = rig.store.slot_wait(plain.id).unwrap().unwrap();
        assert_eq!(wait.since_ms.is_some(), review);
    }
}

#[test]
fn an_ordinary_ticket_stays() {
    for case in ["nothing waits", "no other host", "not saved", "urgent"] {
        let rig = waiting_rig("own-stays");
        let waiting = (case != "nothing waits").then_some(Reason::LaneCap);
        let mut dispatcher = mover(&rig);
        let plain = placed_beside(&rig, case != "not saved", waiting);
        if case == "no other host" {
            rig.fill("rh2");
        }
        if case == "urgent" {
            rig.store
                .set_priority(
                    plain.id,
                    crate::types::Priority::Urgent,
                    "owner",
                    Some("stopped work"),
                )
                .unwrap();
        }
        dispatcher.move_for_own_work().unwrap();
        assert_eq!(why_moved(&rig, plain.id), None, "{case}");
        assert!(rig.shared.lock().yielding.is_empty(), "{case}");
    }
}

#[test]
fn a_running_job_is_left_alone_and_its_ticket_yields() {
    let rig = waiting_rig("own-yields");
    let mut dispatcher = mover(&rig);
    let plain = placed_beside(&rig, true, Some(Reason::LaneCap));
    let run = rig.store.start_run(plain.id, "mac").unwrap();
    rig.store.new_job(run, plain.id, JobKind::Build).unwrap();
    dispatcher.move_for_own_work().unwrap();
    assert_eq!(why_moved(&rig, plain.id), None);
    assert!(rig.shared.lock().yielding.contains(&plain.id));
}

/// A pass holds `noting` from its last `yields` check until its next job is
/// reserved: the note waits for it.
#[test]
fn a_note_waits_while_a_pass_reserves_its_next_job() {
    let rig = waiting_rig("own-note-waits");
    let mut dispatcher = mover(&rig);
    let plain = placed_beside(&rig, true, Some(Reason::LaneCap));
    let run = rig.store.start_run(plain.id, "mac").unwrap();
    rig.store.new_job(run, plain.id, JobKind::Build).unwrap();
    let (told, hear) = std::sync::mpsc::channel();
    rig.shared.tell_when_notes_wait(told.clone());
    let reserving = rig.shared.hold_notes();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            dispatcher.move_for_own_work().unwrap();
            told.send("noted").unwrap();
        });
        assert_eq!(hear.recv().unwrap(), "waiting");
        assert!(rig.shared.lock().yielding.is_empty());
        drop(reserving);
    });
    assert!(rig.shared.lock().yielding.contains(&plain.id));
}

/// Records, as a moved ticket's worktree is removed partway through a tick,
/// whether `noted` is still told to yield.
struct MidTick {
    shared: Arc<Shared>,
    noted: TicketId,
    seen: std::sync::Mutex<Vec<bool>>,
}

impl Lanes for MidTick {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        Idle.pass(id, shared)
    }

    fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError> {
        Idle.main_ci(repo)
    }

    fn remove_worktree(&self, _: &str, _: &str, _: TicketId) -> Result<(), PortError> {
        let yields = self.shared.lock().yielding.contains(&self.noted);
        self.seen.lock().unwrap().push(yields);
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
fn a_noted_ticket_stays_noted_while_a_later_tick_runs() {
    let rig = super::rig(
        "own-yields-mid-tick",
        &[("mac", "mac"), ("rh2", "linux"), ("rh1", "linux")],
    );
    rig.store.start_yardd_run().unwrap();
    // Read first by a tick, and unsaved until the second one.
    let mover_first = placed_beside(&rig, false, None);
    let busy = placed_beside(&rig, true, None);
    let run = rig.store.start_run(busy.id, "mac").unwrap();
    rig.store.new_job(run, busy.id, JobKind::Build).unwrap();
    let lanes = Arc::new(MidTick {
        shared: rig.shared.clone(),
        noted: busy.id,
        seen: Default::default(),
    });
    let mut dispatcher = Dispatcher::new(
        rig.config.clone(),
        rig.clock.clone(),
        lanes.clone(),
        rig.shared.clone(),
    )
    .unwrap();
    rig.store.yardd_ticked().unwrap();
    let own = rig.ticket(&[LABEL]);
    rig.store
        .wait_set(own.id, &Waiting::new(Reason::LaneCap).on("mac"))
        .unwrap();
    dispatcher.move_for_own_work().unwrap();
    assert!(rig.shared.lock().yielding.contains(&busy.id));
    let job = rig.store.jobs(mover_first.id).unwrap()[0].id;
    rig.store
        .append_event(
            mover_first.id,
            crate::store::WIP_SAVED,
            &serde_json::json!({"commit": "abc", "after_job": job.0}),
        )
        .unwrap();
    dispatcher.move_for_own_work().unwrap();
    assert_eq!(*lanes.seen.lock().unwrap(), [true]);
}
