//! The job cap: model jobs over the cap, their order, and holds.

use super::*;
use crate::StoreConfig;

/// A store holding `count` tickets, each claimed by the gate's holder a
/// minute after the one before, so the first has the earliest claim.
fn claimed(count: usize) -> (Store, Vec<TicketId>) {
    let (store, clock) = store();
    let ids = (0..count)
        .map(|n| {
            clock.advance(Duration::from_secs(60));
            let id = ticket(&store, &format!("t{n}"), &[]).id;
            store.claim(id, HOLDER, LEASE).unwrap();
            id
        })
        .collect();
    (store, ids)
}

fn model_job(ticket: TicketId) -> JobSpec {
    JobSpec {
        models: None,
        ticket,
        ..spec(JobKind::Build)
    }
}

/// Start `ticket`'s build under the key `b<ticket>`: `true` if it got a
/// job slot, `false` if it was held for one.
fn try_job(gate: &Gated, ticket: TicketId) -> bool {
    match gate.start(&format!("b{}", ticket.0), &model_job(ticket)) {
        Ok(_) => true,
        Err(PortError::RateLimited { port, .. }) => {
            assert_eq!(port, "yardd");
            false
        }
        Err(error) => panic!("{error:?}"),
    }
}

#[test]
fn access_only_ends_an_unstarted_job_even_with_a_global_pause() {
    let jobs = Held::default();
    let slots = BuildSlots::new(1);
    let (store, ids) = claimed(1);
    let id = ids[0];
    let run = store.start_run(id, "lane-host").unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap();
    store.pause_as_owner("keep the global pause").unwrap();
    let mut gate = gate(&jobs, &slots, &store, FOREVER);
    gate.paused = &|| Some("example/widgets: access_only".to_string());
    assert!(matches!(
        gate.start(&job.key, &model_job(id)),
        Err(PortError::RateLimited { held_by: HeldBy::RepoPaused(detail), .. })
            if detail == "example/widgets: access_only"
    ));
    assert!(store.unfinished_jobs(id).unwrap().is_empty());
    assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
    assert_eq!(slots.jobs_in_use(), 0);
    assert!(store.pause().unwrap().is_some());
}

fn other_job() -> JobAsk {
    JobAsk {
        ticket: None,
        repo: "example/other".to_string(),
        fix: false,
    }
}

#[test]
fn a_model_job_over_the_job_cap_is_held_and_a_check_takes_no_job_slot() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(1);
    let gate = gate(&jobs, &slots, &store, FOREVER);

    assert!(try_job(&gate, ids[0]));
    assert_eq!(slots.jobs_in_use(), 1);
    // A second model job is held at once, not queued: the pass ends as a
    // wait on yardd and nothing starts.
    let review = JobSpec {
        models: None,
        ticket: ids[0],
        ..spec(JobKind::Review)
    };
    match gate.start("r1", &review) {
        Err(PortError::RateLimited { port, message, .. }) => {
            assert_eq!(port, "yardd");
            assert!(message.contains("1 of 1 job slots"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(jobs.running.load(Ordering::SeqCst), 1);
    // A check takes a build slot and no job slot; the model job took
    // no build slot.
    let check = JobSpec {
        models: None,
        ticket: ids[0],
        ..spec(JobKind::Check)
    };
    gate.start("c1", &check).unwrap();
    assert_eq!(slots.in_use(), 1);
    assert_eq!(slots.jobs_in_use(), 1);
    // The job's end frees its job slot.
    jobs.end("b1");
    gate.wait(&JobHandle("b1".to_string())).unwrap();
    assert_eq!(slots.jobs_in_use(), 0);
    assert!(try_job(&gate, ids[0]));
}

#[test]
fn a_start_refused_a_slot_reads_nothing_for_its_brief_and_the_one_let_in_reads_once() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(1);
    let gate = gate(&jobs, &slots, &store, FOREVER);
    slots.reserve_job("x", None, other_job());
    let reads = std::cell::Cell::new(0);
    let fill = |_: &mut JobSpec| {
        reads.set(reads.get() + 1);
        Ok(())
    };
    let start = || gate.start_filled("b1", &model_job(ids[0]), None, &fill);

    for _ in 0..3 {
        assert!(matches!(start(), Err(PortError::RateLimited { .. })));
    }
    assert_eq!(reads.get(), 0);
    slots.free_key("x");
    start().unwrap();
    assert_eq!(reads.get(), 1);
}

#[test]
fn a_free_job_slot_goes_by_effective_priority_then_the_earlier_claim() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(3);
    let [first, second, urgent] = [ids[0], ids[1], ids[2]];
    // Claimed last, but urgent.
    store
        .set_priority(
            urgent,
            crate::types::Priority::Urgent,
            "surveyor",
            Some("a user is down"),
        )
        .unwrap();
    let gate = gate(&jobs, &slots, &store, FOREVER);
    slots.reserve_job("x", None, other_job());
    for ticket in [second, first, urgent] {
        assert!(!try_job(&gate, ticket));
    }

    slots.free_key("x");
    assert!(
        !try_job(&gate, first),
        "the slot is kept for the urgent one"
    );
    assert!(!try_job(&gate, second));
    assert!(try_job(&gate, urgent));

    slots.free_key(&format!("b{}", urgent.0));
    assert!(
        !try_job(&gate, second),
        "the slot is kept for the earlier claim"
    );
    assert!(try_job(&gate, first));
}

#[test]
fn a_paused_repo_waiter_does_not_reserve_another_repos_job_slot() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(1);
    let first = ids[0];
    let mut other = crate::store::testing::new_ticket("other repo", &[]);
    other.repo = "example/other".into();
    let second = store.new_ticket(&other).unwrap().id;
    store.claim(second, HOLDER, LEASE).unwrap();
    let gate = gate(&jobs, &slots, &store, FOREVER);
    slots.reserve_job("full", None, other_job());
    assert!(!try_job(&gate, first));
    slots.end_pass(first);
    store
        .set_repo_pause(
            "example/widgets",
            &crate::store::Pause {
                by: "owner".into(),
                reason: None,
                since: crate::types::Timestamp(0),
            },
        )
        .unwrap();
    slots.free_key("full");
    assert!(
        try_job(&gate, second),
        "a paused repo must not hold the free job slot"
    );
}

#[test]
fn a_red_mains_fix_may_run_over_the_role_cap_one_per_repo_under_the_ceiling() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(2));
    let (store, ids) = claimed(4);
    let [running, urgent, fix, second_fix] = [ids[0], ids[1], ids[2], ids[3]];
    store
        .set_priority(
            urgent,
            crate::types::Priority::Urgent,
            "surveyor",
            Some("a user is down"),
        )
        .unwrap();
    for id in [fix, second_fix] {
        store
            .set_fixes_main(id, true, "surveyor", Some("main is red"))
            .unwrap();
    }
    store.record_main("example/widgets", true).unwrap();
    let gate = gate(&jobs, &slots, &store, FOREVER);

    assert!(try_job(&gate, running));
    assert!(!try_job(&gate, urgent));
    assert!(try_job(&gate, fix), "the fix runs over the role's cap");
    assert_eq!(slots.jobs_in_use(), 2);
    assert!(!try_job(&gate, second_fix), "one fix per repo");
}

#[test]
fn a_held_release_on_a_green_main_gives_no_fix_first_claim_on_slots() {
    let (store, ids) = claimed(1);
    let fix = ids[0];
    store
        .set_fixes_main(fix, true, "surveyor", Some("main is red"))
        .unwrap();
    let repo = store.ticket(fix).unwrap().repo;
    store
        .condition_open(&crate::store::release_condition(&repo), None)
        .unwrap();
    assert!(
        !fixes_red_main(&store, fix),
        "a release is held, main is green"
    );
    store.record_main(&repo, true).unwrap();
    assert!(fixes_red_main(&store, fix));
}

#[test]
fn at_the_ceiling_a_red_mains_fix_takes_the_next_slot_ahead_of_an_older_urgent_ticket() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(2);
    let [urgent, fix] = [ids[0], ids[1]];
    store
        .set_priority(
            urgent,
            crate::types::Priority::Urgent,
            "surveyor",
            Some("a user is down"),
        )
        .unwrap();
    store
        .set_fixes_main(fix, true, "surveyor", Some("main is red"))
        .unwrap();
    store.record_main("example/widgets", true).unwrap();
    let gate = gate(&jobs, &slots, &store, FOREVER);
    slots.reserve_job("x", None, other_job());
    assert!(!try_job(&gate, urgent));
    assert!(!try_job(&gate, fix), "the ceiling holds a fix too");

    slots.free_key("x");
    assert!(!try_job(&gate, urgent));
    assert!(try_job(&gate, fix));
}

#[test]
fn with_main_green_the_fixes_main_mark_changes_nothing() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(2));
    let (store, ids) = claimed(3);
    let [running, urgent, fix] = [ids[0], ids[1], ids[2]];
    store
        .set_priority(
            urgent,
            crate::types::Priority::Urgent,
            "surveyor",
            Some("a user is down"),
        )
        .unwrap();
    store
        .set_fixes_main(fix, true, "surveyor", Some("main is red"))
        .unwrap();
    store.record_main("example/widgets", false).unwrap();
    let gate = gate(&jobs, &slots, &store, FOREVER);

    assert!(try_job(&gate, running));
    assert!(!try_job(&gate, fix), "no run over the cap");
    assert!(!try_job(&gate, urgent));
    slots.free_key(&format!("b{}", running.0));
    assert!(!try_job(&gate, fix), "the urgent ticket goes first");
    assert!(try_job(&gate, urgent));
}

#[test]
fn a_reserved_job_holds_the_job_cap_until_its_job_ends_or_is_stopped() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(1);
    let gate = gate(&jobs, &slots, &store, FOREVER);
    // A pending job found at restart, with no handle yet.
    slots.reserve_job("p0", None, other_job());
    assert!(!try_job(&gate, ids[0]));
    gate.stop("p0").unwrap();
    assert_eq!(slots.jobs_in_use(), 0);
    assert!(try_job(&gate, ids[0]));
}

#[test]
fn a_roles_activation_starts_with_the_job_cap_full_and_takes_no_slot() {
    let jobs = Held::default();
    let slots = BuildSlots::new(1);
    slots.set_job_caps(Some(1), Some(1));
    slots.reserve_job("x", None, other_job());
    let (store, ids) = claimed(1);
    let gate = gate(&jobs, &slots, &store, FOREVER);
    let activation = JobSpec {
        models: None,
        ticket: ids[0],
        ..spec(JobKind::Activation)
    };
    gate.start("a1", &activation).unwrap();
    assert_eq!(jobs.running.load(Ordering::SeqCst), 1);
    assert_eq!(slots.jobs_in_use(), 1);
    assert_eq!(slots.in_use(), 0);
}

/// A launch whose call failed with the connection may have reached the
/// worker. It keeps its job slot until the host registers again: listed,
/// it is a job and keeps the slot; not listed, it never started and the
/// slot is freed.
#[test]
fn a_launch_lost_with_the_connection_keeps_its_job_slot_until_the_host_registers() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(2);
    let gate = gate(&jobs, &slots, &store, FOREVER);
    jobs.down.store(true, Ordering::SeqCst);
    let key = format!("b{}", ids[0].0);
    match gate.start(&key, &model_job(ids[0])) {
        Err(PortError::HostDown { .. }) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(slots.jobs_in_use(), 1, "kept: the job may run on");
    jobs.down.store(false, Ordering::SeqCst);
    assert!(!try_job(&gate, ids[1]), "nothing starts beside it");

    // The host registers again and lists no such job.
    slots.reconcile_jobs(&[]);
    assert_eq!(slots.jobs_in_use(), 0);
    assert!(try_job(&gate, ids[1]));

    // Another launch lost; this time the host lists the job.
    slots.free_key(&format!("b{}", ids[1].0));
    jobs.down.store(true, Ordering::SeqCst);
    assert!(gate.start(&key, &model_job(ids[0])).is_err());
    assert_eq!(slots.jobs_in_use(), 1);
    slots.reconcile_jobs(&[(key.clone(), false)]);
    assert_eq!(slots.jobs_in_use(), 1, "a listed job keeps its slot");
    // Once reconciled it is an ordinary job: its end frees the slot.
    slots.free_handle(&JobHandle(key));
    assert_eq!(slots.jobs_in_use(), 0);
}

/// A slot is a build, not a session (D-178-2): a build job starts
/// while every build slot is held, and takes none.
#[test]
fn a_build_job_starts_while_every_build_slot_is_held() {
    let jobs = Held::default();
    let slots = BuildSlots::new(1);
    slots.set_job_caps(Some(1), Some(1));
    slots.reserve("held-build", None);
    let (store, ids) = claimed(1);
    let gate = gate(&jobs, &slots, &store, Duration::ZERO);
    assert!(try_job(&gate, ids[0]));
    assert_eq!((slots.in_use(), slots.jobs_in_use()), (1, 1));
    assert_eq!(gate.slot(&format!("b{}", ids[0].0)), None);
}

/// A waiter whose priority changed is ranked as it stands now.
#[test]
fn a_waiter_ranked_by_a_priority_it_no_longer_has_is_ranked_afresh() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(2);
    let [first, second] = [ids[0], ids[1]];
    store
        .set_priority(
            first,
            crate::types::Priority::Urgent,
            "surveyor",
            Some("a user is down"),
        )
        .unwrap();
    let gate = gate(&jobs, &slots, &store, FOREVER);
    slots.reserve_job("x", None, other_job());
    assert!(!try_job(&gate, first));
    assert!(!try_job(&gate, second));
    slots.free_key("x");
    // The first ticket is lowered: the second, normal, now ranks ahead.
    store
        .set_priority(first, crate::types::Priority::Low, "surveyor", None)
        .unwrap();
    assert!(try_job(&gate, second));
}

/// The gate's brake uses the factor the pass began with: a ticket at 2.5
/// times the median starts under the default 8 and is stopped under 2,
/// with the 2 in `spend.stopped`.
#[test]
fn the_gate_brakes_by_the_spend_factor_it_was_given() {
    use crate::ports::job_runner::JobState;
    use crate::ports::job_runner::Usage;
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    let (store, ids) = claimed(5);
    let spend = |id: TicketId, cost: f64| {
        let run = store.start_run(id, "lane-host").unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap();
        let model = crate::ports::job_runner::JobModel::of("example/large", "example");
        store
            .set_job_model(job.id, &model, crate::types::Tier::Normal)
            .unwrap();
        store.set_job_handle(job.id, "job").unwrap();
        let usage = Usage {
            cost_usd: Some(cost),
            cost_estimated: Some(false),
            ..Usage::default()
        };
        store
            .finish_job_using(job.id, JobState::Succeeded, "log", Some(100), &usage)
            .unwrap();
        store.end_run(run, "done").unwrap();
    };
    for merged in &ids[..3] {
        spend(*merged, 1.0);
        let merge = serde_json::json!({"pr": 1, "commit": "m"});
        store.append_event(*merged, "merge.done", &merge).unwrap();
        store.close_ticket(*merged).unwrap();
    }
    let costly = ids[3];
    spend(costly, 2.5);
    let default = gate(&jobs, &slots, &store, FOREVER);
    assert!(try_job(&default, costly), "8 times $1 lets $2.5 start");

    let tight = Gated {
        spend_factor: 2,
        host_check: None,
        remote: None,
        paused: &|| None,
        ..gate(&jobs, &slots, &store, FOREVER)
    };
    let error = tight
        .start("again", &model_job(costly))
        .expect_err("2 times $1 stops $2.5");
    assert!(format!("{error:?}").contains("spend brake"), "{error:?}");
    let events = store.events(costly).unwrap();
    let stop = events.iter().rev().find(|e| e.name == "spend.stopped");
    assert_eq!(stop.map(|e| e.payload["factor"].clone()), Some(2.into()));
}

/// After an unpark the brake is armed again: it stops the ticket once more
/// when its cost passes its cost at the last `spend.stopped` plus the limit.
#[test]
fn the_brake_stops_a_ticket_again_after_an_unpark() {
    use crate::ports::job_runner::{JobModel, JobState, Usage};
    let (store, ids) = claimed(5);
    let spend = |id: TicketId, cost: f64| {
        let run = store.start_run(id, "lane-host").unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap();
        let model = JobModel::of("example/large", "example");
        store
            .set_job_model(job.id, &model, crate::types::Tier::Normal)
            .unwrap();
        store.set_job_handle(job.id, "job").unwrap();
        let usage = Usage {
            cost_usd: Some(cost),
            cost_estimated: Some(false),
            ..Usage::default()
        };
        store
            .finish_job_using(job.id, JobState::Succeeded, "log", Some(100), &usage)
            .unwrap();
        store.end_run(run, "done").unwrap();
    };
    for merged in &ids[..3] {
        spend(*merged, 1.0);
        let merge = serde_json::json!({"pr": 1, "commit": "m"});
        store.append_event(*merged, "merge.done", &merge).unwrap();
        store.close_ticket(*merged).unwrap();
    }
    let costly = ids[3];
    let brake = || {
        let mut medians = crate::dispatcher::Medians::new();
        crate::dispatcher::brake(&store, costly, &mut medians, 2).unwrap()
    };
    spend(costly, 2.5);
    assert!(brake(), "$2.5 passes 2 times $1");
    store
        .append_event(
            costly,
            "unparked",
            &serde_json::json!({"by": "coordinator"}),
        )
        .unwrap();
    spend(costly, 1.0);
    assert!(
        !brake(),
        "$3.5 is under the stop cost $2.5 plus the limit $2"
    );
    spend(costly, 2.0);
    assert!(brake(), "$5.5 passes $4.5, so the second stop comes");
}

/// Each unpark grants one more limit's worth, measured from the last stop:
/// after two unparks the third stop comes at the second stop's cost plus the
/// limit. A stop not yet unparked is not appended again.
#[test]
fn the_third_stop_is_measured_from_the_second() {
    use crate::ports::job_runner::{JobModel, JobState, Usage};
    let (store, ids) = claimed(5);
    let spend = |id: TicketId, cost: f64| {
        let run = store.start_run(id, "lane-host").unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap();
        let model = JobModel::of("example/large", "example");
        store
            .set_job_model(job.id, &model, crate::types::Tier::Normal)
            .unwrap();
        store.set_job_handle(job.id, "job").unwrap();
        let usage = Usage {
            cost_usd: Some(cost),
            cost_estimated: Some(false),
            ..Usage::default()
        };
        store
            .finish_job_using(job.id, JobState::Succeeded, "log", Some(100), &usage)
            .unwrap();
        store.end_run(run, "done").unwrap();
    };
    for merged in &ids[..3] {
        spend(*merged, 1.0);
        let merge = serde_json::json!({"pr": 1, "commit": "m"});
        store.append_event(*merged, "merge.done", &merge).unwrap();
        store.close_ticket(*merged).unwrap();
    }
    let costly = ids[3];
    let brake = || {
        let mut medians = crate::dispatcher::Medians::new();
        crate::dispatcher::brake(&store, costly, &mut medians, 2).unwrap()
    };
    let unpark = || {
        store
            .append_event(
                costly,
                "unparked",
                &serde_json::json!({"by": "coordinator"}),
            )
            .unwrap();
    };
    spend(costly, 2.5);
    assert!(brake(), "$2.5 passes 2 times $1");
    assert!(!brake(), "a stop not unparked is not appended again");
    unpark();
    spend(costly, 2.0);
    assert!(!brake(), "$4.5 does not pass $2.5 plus $2");
    spend(costly, 0.5);
    assert!(brake(), "$5 passes $4.5: the second stop");
    unpark();
    spend(costly, 1.8);
    assert!(!brake(), "$6.8 is under the second stop $5 plus $2");
    spend(costly, 0.4);
    assert!(brake(), "$7.2 passes $7: the third stop");
    let stops: Vec<f64> = store
        .events(costly)
        .unwrap()
        .iter()
        .filter(|e| e.name == "spend.stopped")
        .map(|e| e.payload["cost_usd"].as_f64().unwrap())
        .collect();
    assert_eq!(stops.len(), 3);
    assert!((stops[2] - 7.2).abs() < 1e-9, "{stops:?}");
}

/// A stop from the old token brake records no `cost_usd`. After an unpark the
/// ticket gets one more limit on top of what it had cost by that stop, not
/// on top of $0.
#[test]
fn a_stop_with_no_recorded_cost_is_measured_from_the_jobs_started_by_then() {
    use crate::ports::job_runner::{JobModel, JobState, Usage};
    let (store, clock) = store();
    let mut ids = Vec::new();
    for n in 0..4 {
        clock.advance(Duration::from_secs(60));
        let id = ticket(&store, &format!("t{n}"), &[]).id;
        store.claim(id, HOLDER, LEASE).unwrap();
        ids.push(id);
    }
    let spend = |id: TicketId, cost: f64| {
        clock.advance(Duration::from_secs(60));
        let run = store.start_run(id, "lane-host").unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap();
        let model = JobModel::of("example/large", "example");
        store
            .set_job_model(job.id, &model, crate::types::Tier::Normal)
            .unwrap();
        store.set_job_handle(job.id, "job").unwrap();
        let usage = Usage {
            cost_usd: Some(cost),
            cost_estimated: Some(false),
            ..Usage::default()
        };
        store
            .finish_job_using(job.id, JobState::Succeeded, "log", Some(100), &usage)
            .unwrap();
        store.end_run(run, "done").unwrap();
    };
    for merged in &ids[..3] {
        spend(*merged, 1.0);
        let merge = serde_json::json!({"pr": 1, "commit": "m"});
        store.append_event(*merged, "merge.done", &merge).unwrap();
        store.close_ticket(*merged).unwrap();
    }
    let old = ids[3];
    let brake = || {
        let mut medians = crate::dispatcher::Medians::new();
        crate::dispatcher::brake(&store, old, &mut medians, 2).unwrap()
    };
    spend(old, 12.0);
    clock.advance(Duration::from_secs(60));
    let legacy = serde_json::json!({"measure": "tokens", "tokens": 9000, "median_tokens": 100});
    store.append_event(old, "spend.stopped", &legacy).unwrap();
    clock.advance(Duration::from_secs(60));
    store
        .append_event(old, "unparked", &serde_json::json!({"by": "coordinator"}))
        .unwrap();
    assert!(!brake(), "$12 at the stop is not new spend");
    spend(old, 1.5);
    assert!(!brake(), "$13.5 is under $12 plus $2");
    spend(old, 1.0);
    assert!(brake(), "$14.5 passes $14");
}

/// With `wait_secs = 0` a refused job asks again at once; its place does
/// not end by a clock (D-340-2). The slot frees, the normal ticket asks
/// first and is refused, and the urgent one gets it.
#[test]
fn a_refused_waiter_keeps_its_place_with_a_zero_retry() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(2);
    let [normal, urgent] = [ids[0], ids[1]];
    store
        .set_priority(
            urgent,
            crate::types::Priority::Urgent,
            "surveyor",
            Some("a user is down"),
        )
        .unwrap();
    let gate = Gated {
        spend_factor: crate::config::Limits::DEFAULT.spend_factor,
        host_check: None,
        remote: None,
        paused: &|| None,
        retry: Duration::ZERO,
        ..gate(&jobs, &slots, &store, FOREVER)
    };
    slots.reserve_job("x", None, other_job());
    assert!(!try_job(&gate, normal));
    assert!(!try_job(&gate, urgent));
    // Each pass ended with its job refused: both keep their places.
    slots.end_pass(normal);
    slots.end_pass(urgent);
    assert_eq!(slots.job_waiting().len(), 2);
    slots.free_key("x");
    assert!(!try_job(&gate, normal), "kept for the urgent ticket");
    assert!(try_job(&gate, urgent));
}

/// A pass that ends without asking again (the ticket parked, was held,
/// lost its lane or closed) ends the ticket's wait, so it never keeps a
/// slot from a ticket that will ask.
#[test]
fn a_waiter_whose_pass_ended_without_asking_again_keeps_no_slot() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(2);
    let [first, second] = [ids[0], ids[1]];
    let gate = gate(&jobs, &slots, &store, FOREVER);
    slots.reserve_job("x", None, other_job());
    assert!(!try_job(&gate, first));
    assert!(!try_job(&gate, second));
    slots.end_pass(first);
    slots.end_pass(second);
    slots.free_key("x");
    assert_eq!(slots.job_waiting().len(), 2);
    // The first ticket's next pass parks without asking.
    slots.end_pass(first);
    assert_eq!(slots.job_waiting(), vec![second]);
    assert!(try_job(&gate, second));
}

/// `yardd` keeps the waiting set in memory: after a restart it is empty
/// and the first ticket to ask gets the free slot, though a ticket ranked
/// above it has not yet asked (D-340-2).
#[test]
fn after_a_restart_the_first_to_ask_gets_the_free_slot() {
    let jobs = Held::default();
    let (store, ids) = claimed(2);
    let [older, urgent] = [ids[0], ids[1]];
    store
        .set_priority(
            urgent,
            crate::types::Priority::Urgent,
            "surveyor",
            Some("a user is down"),
        )
        .unwrap();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let gate = gate(&jobs, &slots, &store, FOREVER);
    assert!(slots.job_waiting().is_empty());
    assert!(try_job(&gate, older), "the first to ask takes the slot");
    assert!(!try_job(&gate, urgent));
}

/// A check starts with the host's build cap in effect, which its runner
/// divides the cores by (repos.md section 5).
#[test]
fn a_check_starts_with_the_build_cap_in_effect() {
    let jobs = Held::default();
    let slots = BuildSlots::new(5);
    let (store, ids) = claimed(1);
    let gate = gate(&jobs, &slots, &store, Duration::ZERO);
    let check = JobSpec {
        models: None,
        ticket: ids[0],
        ..spec(JobKind::Check)
    };
    gate.start("c1", &check).unwrap();
    assert_eq!(*jobs.builds.lock().unwrap(), [Some(5)]);
}

/// A check takes no job slot, so its ticket is not waiting for one.
#[test]
fn a_check_keeps_no_job_slot_from_a_lower_ticket() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(2);
    let [first, second] = [ids[0], ids[1]];
    let gate = gate(&jobs, &slots, &store, Duration::ZERO);
    slots.reserve_job("x", None, other_job());
    assert!(!try_job(&gate, first));
    slots.free_key("x");
    let check = JobSpec {
        models: None,
        ticket: first,
        ..spec(JobKind::Check)
    };
    gate.start("c1", &check).unwrap();
    assert!(slots.job_waiting().is_empty());
    let review = JobSpec {
        models: None,
        ticket: second,
        ..spec(JobKind::Review)
    };
    gate.start("r2", &review).unwrap();
}

/// A blocked waiter cannot launch and must not hold a free slot.
#[test]
fn a_blocked_waiter_keeps_no_free_job_slot() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(3);
    let [first, second, blocker] = [ids[0], ids[1], ids[2]];
    let gate = gate(&jobs, &slots, &store, FOREVER);
    slots.reserve_job("x", None, other_job());
    assert!(!try_job(&gate, first));
    assert!(!try_job(&gate, second));
    slots.end_pass(first);
    slots.end_pass(second);
    store.block(first, blocker).unwrap();
    slots.free_key("x");
    assert!(try_job(&gate, second), "blocked waiter held a free slot");
    slots.free_key(&format!("b{}", second.0));
    store.close_ticket(blocker).unwrap();
    assert!(try_job(&gate, first), "unblocked ticket can ask again");
}

/// A waiter whose ticket was stopped does not keep a free slot from a
/// ticket that may take it, for the interval it would otherwise stay.
#[test]
fn a_waiter_whose_ticket_was_stopped_keeps_no_slot() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(2);
    let [first, second] = [ids[0], ids[1]];
    let gate = gate(&jobs, &slots, &store, FOREVER);
    slots.reserve_job("x", None, other_job());
    assert!(!try_job(&gate, first));
    assert!(!try_job(&gate, second));
    slots.free_key("x");
    assert!(!try_job(&gate, second), "kept for the earlier claim");
    // The owner stops the first ticket: its rank no longer counts.
    store
        .append_event(
            first,
            "parked",
            &serde_json::json!({"reason": "stopped", "step": "build", "seen": "", "logs": []}),
        )
        .unwrap();
    assert!(try_job(&gate, second));
}

/// A waiter that lost its claim, or was held, will not ask for a slot
/// until its lane is taken anew: an urgent one does not keep a free slot
/// from a ticket that will (D-340-2).
#[test]
fn a_waiter_that_lost_its_lane_or_was_held_keeps_no_slot() {
    for held in [false, true] {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let (store, ids) = claimed(2);
        let [urgent, normal] = [ids[0], ids[1]];
        store
            .set_priority(
                urgent,
                crate::types::Priority::Urgent,
                "surveyor",
                Some("a user is down"),
            )
            .unwrap();
        let gate = gate(&jobs, &slots, &store, FOREVER);
        slots.reserve_job("x", None, other_job());
        assert!(!try_job(&gate, urgent));
        assert!(!try_job(&gate, normal));
        slots.end_pass(urgent);
        slots.end_pass(normal);
        slots.free_key("x");
        assert!(!try_job(&gate, normal), "kept for the urgent ticket");
        slots.end_pass(normal);

        // The urgent ticket's claim lapses, and it may then be held.
        store.release_claim(urgent, HOLDER).unwrap();
        if held {
            store.hold(urgent, &crate::store::Hold::Sighting).unwrap();
        }
        assert!(try_job(&gate, normal), "held = {held}");
    }
}

/// Routes a job as the review router does: review trust is read as the
/// launch is made, and the launch is refused when it differs from the
/// route the gate counted the job on. A trust-on may come first.
struct Routing<'a> {
    held: &'a Held,
    store: &'a Store,
    /// Turn trust on as the launch is made, as a `trust-on` between the
    /// gate's read and the router's.
    flips: AtomicBool,
}

impl JobRunner for Routing<'_> {
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.held.start(key, spec)
    }
    fn start_routed(
        &self,
        key: &str,
        spec: &JobSpec,
        expect: Option<bool>,
    ) -> Result<JobHandle, PortError> {
        if self.flips.swap(false, Ordering::SeqCst) {
            self.store.trust_reviews("admin").unwrap();
        }
        let review = self.store.review_trusted().unwrap();
        if expect.is_some_and(|expected| expected != review) {
            return Err(PortError::RateLimited {
                port: "yardd",
                wait: Duration::ZERO,
                message: crate::ports::job_runner::remote::REROUTED.to_string(),
                held_by: HeldBy::Port,
            });
        }
        self.start(key, spec)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.held.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.held.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.held.wait(job)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.held.result(job)
    }
}

/// The gate counts a review's slot on the host the router sends it to,
/// or the job does not start. When trust turns on between the gate's
/// read and the router's, the lane host's slot is freed and nothing
/// runs on the review worker over its cap; the next try counts the job
/// on the review worker and holds to its cap.
#[test]
fn a_review_whose_route_changed_after_the_gate_starts_nothing_and_counts_on_the_next_try() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    let review = BuildSlots::new(0);
    slots.set_job_caps(Some(1), Some(1));
    // The review worker's job cap is full.
    review.set_job_caps(Some(0), Some(0));
    let (store, ids) = claimed(1);
    let ticket = ids[0];
    let routing = Routing {
        held: &jobs,
        store: &store,
        flips: AtomicBool::new(true),
    };
    let gated = Gated {
        jobs: &routing,
        review_slots: Some(&review),
        ..gate(&jobs, &slots, &store, FOREVER)
    };
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Review).unwrap();
    let spec = JobSpec {
        models: None,
        ticket,
        ..spec(JobKind::Review)
    };
    // Trust read off at the gate, on at the router: refused, and the
    // lane host's slot is not held.
    match gated.start(&job.key, &spec) {
        Err(PortError::RateLimited { message, wait, .. }) => {
            assert_eq!(message, crate::ports::job_runner::remote::REROUTED);
            assert_eq!(wait, Duration::from_secs(60));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
    assert_eq!(slots.jobs_in_use(), 0);
    assert_eq!(review.jobs_in_use(), 0);
    // Trust is on at the gate now: the review worker's full cap holds
    // the job, and nothing starts there.
    // The pool that refused is the review worker's, and the wait names it.
    match gated.start(&job.key, &spec) {
        Err(PortError::RateLimited {
            held_by: HeldBy::JobCap { host, .. },
            ..
        }) => assert_eq!(host, crate::store::REVIEW_WORKER),
        other => panic!("{other:?}"),
    }
    assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
    // With room, it is counted on the review worker alone.
    review.set_job_caps(Some(1), Some(1));
    gated.start(&job.key, &spec).unwrap();
    assert_eq!(review.jobs_in_use(), 1);
    assert_eq!(slots.jobs_in_use(), 0);
}

/// P-9481: a host at job cap 0 is draining, so a review, behaviour or
/// verify job of its tickets waits though the review worker's pool has room.
/// Raised again, the job starts and counts on the review worker alone.
#[test]
fn with_the_lane_hosts_job_cap_at_0_a_review_routed_job_does_not_start() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(0), Some(0));
    let review = BuildSlots::new(0);
    review.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(1);
    store.trust_reviews("admin").unwrap();
    let ticket = ids[0];
    let gated = Gated {
        review_slots: Some(&review),
        ..gate(&jobs, &slots, &store, FOREVER)
    };
    let run = store.start_run(ticket, "lane-host").unwrap();
    let start = |kind: JobKind| {
        let job = store.new_job(run, ticket, kind).unwrap();
        let spec = JobSpec {
            models: None,
            ticket,
            ..spec(kind)
        };
        (gated.start(&job.key, &spec), job.key, spec)
    };
    for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
        match start(kind).0 {
            Err(PortError::RateLimited {
                held_by: HeldBy::JobCap { .. },
                ..
            }) => {}
            other => panic!("{kind:?}: {other:?}"),
        }
        assert_eq!(jobs.running.load(Ordering::SeqCst), 0, "{kind:?}");
        assert_eq!(review.jobs_in_use(), 0, "{kind:?}");
        assert_eq!(slots.jobs_in_use(), 0, "{kind:?}");
    }
    slots.set_job_caps(Some(1), Some(1));
    let (started, _, _) = start(JobKind::Review);
    started.unwrap();
    assert_eq!(review.jobs_in_use(), 1);
    assert_eq!(slots.jobs_in_use(), 0);
}

/// What held `ticket`'s build when its start was refused.
fn held_by(gate: &Gated, key: &str, kind: JobKind, ticket: TicketId) -> HeldBy {
    match gate.start(
        key,
        &JobSpec {
            models: None,
            ticket,
            ..spec(kind)
        },
    ) {
        Err(PortError::RateLimited { held_by, .. }) => held_by,
        other => panic!("{other:?}"),
    }
}

/// worker.md 6b: each hold of a build is one cause word, a wait row's
/// `cause`. The match names every variant, so a new one needs its word.
#[test]
fn every_hold_of_a_build_names_its_cause() {
    let word = |held: &HeldBack| match held {
        HeldBack::Full
        | HeldBack::RepoFull { .. }
        | HeldBack::Guard { .. }
        | HeldBack::Unread
        | HeldBack::Clearing { .. }
        | HeldBack::Unkept { .. }
        | HeldBack::Memory { .. }
        | HeldBack::Disk { .. }
        | HeldBack::Spacing { .. }
        | HeldBack::Restoring
        | HeldBack::TestsFull { .. }
        | HeldBack::Test { .. }
        | HeldBack::MainFix { .. }
        | HeldBack::Urgent { .. }
        | HeldBack::Queued { .. }
        | HeldBack::Marked { .. }
        | HeldBack::Stopped => held.cause(),
    };
    let held = |slots: &BuildSlots, need: &Need| slots.take("b", Duration::ZERO, need).unwrap_err();
    let mut words = Vec::new();

    let slots = BuildSlots::new(1);
    slots.reserve("x", None);
    words.push(word(&held(&slots, &need("small", 0, 0))));
    let slots = BuildSlots::new(2);
    let one = Need {
        builds: Some(1),
        ..need("large", 0, 0)
    };
    slots.reserve_with("l1", None, one.clone());
    words.push(word(&held(&slots, &one)));
    let slots = BuildSlots::new(2);
    slots.set_gauges(Some(reading(20_000, 100)));
    slots.await_gauges();
    words.push(word(&held(&slots, &need("small", 0, 0))));
    for (mem, disk, need) in [
        (20_000, 10, need("small", 0, 0)),
        (2_000, 100, need("small", 0, 0)),
        (6_000, 100, need("big", 8_000, 0)),
        (20_000, 50, need("big", 0, 57)),
    ] {
        let slots = BuildSlots::new(2);
        slots.set_gauges(Some(reading(mem, disk)));
        words.push(word(&held(&slots, &need)));
    }
    assert_eq!(
        words,
        [
            "full",
            "repo_full",
            "unread",
            "guard_disk",
            "guard_memory",
            "memory",
            "disk"
        ]
    );
}

/// A build that waits is noted again when what holds it changes (the
/// guard from disk to memory, then the memory a build needs), and not
/// when only the figures change.
#[test]
fn a_waiting_build_is_noted_on_each_new_cause_and_not_on_new_figures() {
    let slots = Arc::new(BuildSlots::new(2));
    slots.set_gauges(Some(reading(20_000, 10)));
    let (tell, told) = std::sync::mpsc::channel();
    let waiting = {
        let slots = slots.clone();
        std::thread::spawn(move || {
            let noted = |why: &HeldBack| tell.send(why.cause()).unwrap();
            slots.take_noting("b", FOREVER, &need("big", 8_000, 0), &noted)
        })
    };
    assert_eq!(told.recv().unwrap(), "guard_disk");
    slots.set_gauges(Some(reading(2_000, 100)));
    assert_eq!(told.recv().unwrap(), "guard_memory");
    slots.set_gauges(Some(reading(6_000, 100)));
    assert_eq!(told.recv().unwrap(), "memory");
    slots.set_gauges(Some(reading(7_000, 100)));
    slots.set_gauges(Some(reading(20_000, 100)));
    assert_eq!(waiting.join().unwrap(), Ok(1));
    assert_eq!(told.try_iter().collect::<Vec<_>>(), Vec::<&str>::new());
}

/// order.md, Amendment 2026-12-12: a red main's fix takes the next free
/// slot ahead of a build without the mark that waited longer; the other
/// waits as `main_fix` and takes the slot after it. A fix the host does
/// not fit holds nobody back.
#[test]
fn a_red_mains_fix_takes_the_next_free_slot_first() {
    let slots = Arc::new(BuildSlots::new(1));
    slots.reserve("x", None);
    let (tell, told) = std::sync::mpsc::channel();
    let plain = {
        let (slots, tell) = (slots.clone(), tell.clone());
        std::thread::spawn(move || {
            let noted = |why: &HeldBack| tell.send(("plain", why.cause())).unwrap();
            let got = slots.take_noting("plain", FOREVER, &need("small", 0, 0), &noted);
            tell.send(("plain", "took")).unwrap();
            got
        })
    };
    assert_eq!(told.recv().unwrap(), ("plain", "full"));
    let fix = Need {
        fix: true,
        ticket: Some(TicketId(2)),
        ..need("small", 0, 0)
    };
    let fixing = {
        let (slots, tell) = (slots.clone(), tell.clone());
        std::thread::spawn(move || {
            let noted = |why: &HeldBack| tell.send(("fix", why.cause())).unwrap();
            let got = slots.take_noting("fix", FOREVER, &fix, &noted);
            tell.send(("fix", "took")).unwrap();
            got
        })
    };
    assert_eq!(told.recv().unwrap(), ("fix", "full"));
    slots.free_key("x");
    let mut seen = Vec::new();
    while seen.last() != Some(&("fix", "took")) {
        seen.push(told.recv().unwrap());
    }
    assert!(!seen.contains(&("plain", "took")), "{seen:?}");
    assert_eq!(fixing.join().unwrap(), Ok(1));
    slots.free_key("fix");
    assert_eq!(plain.join().unwrap(), Ok(1));

    // A fix held by its repo's ceiling does not hold back another repo.
    let slots = BuildSlots::new(2);
    let ceiling = Need {
        builds: Some(1),
        fix: true,
        ..need("large", 0, 0)
    };
    slots.reserve_with("l1", None, ceiling.clone());
    let waiting = Arc::new(slots);
    let fixing = {
        let slots = waiting.clone();
        std::thread::spawn(move || slots.take("fix", Duration::from_millis(300), &ceiling))
    };
    waiting.until(|taken| taken.fixes.contains_key("fix"));
    assert_eq!(
        waiting.take("small", Duration::ZERO, &need("small", 0, 0)),
        Ok(2)
    );
    assert!(fixing.join().unwrap().is_err());
}

/// DECISION-1102-1: a build marked for this host takes the next free
/// slot ahead of an unmarked build of its level that waited longer; the
/// other waits and takes the slot after it. A marked build the host does
/// not fit holds nobody back.
#[test]
fn a_build_marked_for_the_host_takes_the_next_free_slot_first() {
    {
        let slots = Arc::new(BuildSlots::new(1));
        slots.reserve("x", None);
        let (tell, told) = std::sync::mpsc::channel();
        let plain = need("small", 0, 0);
        let waiting = {
            let (slots, tell) = (slots.clone(), tell.clone());
            std::thread::spawn(move || {
                let noted = |why: &HeldBack| tell.send(("plain", why.cause())).unwrap();
                let got = slots.take_noting("plain", FOREVER, &plain, &noted);
                tell.send(("plain", "took")).unwrap();
                got
            })
        };
        assert_eq!(told.recv().unwrap(), ("plain", "full"));
        let marked = Need {
            marked: true,
            ticket: Some(TicketId(2)),
            ..need("small", 0, 0)
        };
        let marking = {
            let (slots, tell) = (slots.clone(), tell.clone());
            std::thread::spawn(move || {
                let noted = |why: &HeldBack| tell.send(("marked", why.cause())).unwrap();
                let got = slots.take_noting("marked", FOREVER, &marked, &noted);
                tell.send(("marked", "took")).unwrap();
                got
            })
        };
        assert_eq!(told.recv().unwrap(), ("marked", "full"));
        slots.free_key("x");
        let took = loop {
            match told.recv().unwrap() {
                (who, "took") => break who,
                _ => continue,
            }
        };
        assert_eq!(took, "marked");
        slots.free_key(took);
        assert_eq!(waiting.join().unwrap(), Ok(1));
        assert_eq!(marking.join().unwrap(), Ok(1));
    }

    // A marked build held by its repo's ceiling does not hold back another
    // repo.
    let slots = BuildSlots::new(2);
    let ceiling = Need {
        builds: Some(1),
        marked: true,
        ..need("large", 0, 0)
    };
    slots.reserve_with("l1", None, ceiling.clone());
    let waiting = Arc::new(slots);
    let marking = {
        let slots = waiting.clone();
        std::thread::spawn(move || slots.take("marked", Duration::from_millis(300), &ceiling))
    };
    waiting.until(|taken| taken.waiting.contains_key("marked"));
    assert_eq!(
        waiting.take("small", Duration::ZERO, &need("small", 0, 0)),
        Ok(2)
    );
    assert!(marking.join().unwrap().is_err());
}

/// DECISION-1102-1: host checks are ordered by the mark like any build. With
/// one slot taken and two waiting, the marked one gets the slot freed
/// whether the unmarked one is a host check or an ordinary build and the
/// marked one the other, and an unmarked check's kept slot does not hold a
/// marked build back.
#[test]
fn a_marked_build_or_check_goes_before_an_unmarked_check_for_a_slot() {
    // (unmarked is a check, marked is a check)
    for (plain_first, marked_first) in [(true, true), (true, false), (false, true)] {
        let slots = Arc::new(BuildSlots::new(1));
        slots.reserve("x", None);
        let spawn = |key: &'static str, need: Need| {
            let slots = slots.clone();
            std::thread::spawn(move || {
                let got = slots.take(key, FOREVER, &need);
                (key, got)
            })
        };
        let plain = spawn(
            "plain",
            Need {
                first: plain_first,
                ..need("small", 0, 0)
            },
        );
        slots.until(|taken| taken.queued == 1);
        let marked = spawn(
            "marked",
            Need {
                first: marked_first,
                marked: true,
                ticket: Some(TicketId(2)),
                ..need("small", 0, 0)
            },
        );
        slots.until(|taken| taken.queued == 2);
        slots.free_key("x");
        slots.until(|taken| taken.keys.len() == 1);
        let held = slots.lock().keys.keys().next().cloned().unwrap();
        assert_eq!(held, "marked", "check {plain_first}/{marked_first}");
        slots.free_key(&held);
        marked.join().unwrap().1.unwrap();
        plain.join().unwrap().1.unwrap();
    }
}

/// A build that waits is marked and ranked as of when a slot frees, whichever
/// waiter's read sees the change: a mark set while it waits takes the slot, a
/// mark cleared stops holding the others back. The level is read and kept
/// with the mark, so a level that changes follows the same path.
#[test]
fn a_mark_or_level_changed_while_a_build_waits_orders_the_next_slot() {
    use crate::types::Priority::{Normal, Urgent};
    type State = (bool, crate::types::Priority);
    // (state of ticket 1 and 2 at first, and as the slot frees, the winner)
    let cases: [([State; 2], [State; 2], i64); 3] = [
        (
            [(false, Normal), (false, Normal)],
            [(false, Normal), (true, Normal)],
            2,
        ),
        (
            [(true, Normal), (false, Normal)],
            [(false, Normal), (true, Normal)],
            2,
        ),
        (
            [(false, Normal), (false, Normal)],
            [(false, Normal), (false, Urgent)],
            2,
        ),
    ];
    for (first, last, winner) in cases {
        let slots = Arc::new(BuildSlots::new(1));
        slots.reserve("x", None);
        slots.set_refresh(Duration::from_millis(10));
        let truth = Arc::new(Mutex::new(first));
        let spawn = |ticket: i64| {
            let (slots, truth) = (slots.clone(), truth.clone());
            std::thread::spawn(move || {
                let (marked, level) = truth.lock().unwrap()[ticket as usize - 1];
                let first = Need {
                    marked,
                    level,
                    ticket: Some(TicketId(ticket)),
                    ..need("small", 0, 0)
                };
                slots
                    .take_refreshing_marked(
                        &format!("t{ticket}"),
                        Duration::from_secs(20),
                        &first,
                        &|_| {},
                        &mut || false,
                        &mut |_| false,
                        &mut |asked| {
                            let at = asked.ticket.unwrap().0;
                            Some(truth.lock().unwrap()[at as usize - 1])
                        },
                    )
                    .map(|_| ticket)
            })
        };
        let one = spawn(1);
        slots.until(|taken| taken.queued == 1);
        let two = spawn(2);
        slots.until(|taken| taken.queued == 2);
        *truth.lock().unwrap() = last;
        // A host-wide refresh can be performed by either waiter. Free the
        // slot once it has applied the new state to both entries: the winner
        // then comes from the order, not from which thread wakes first.
        slots.until(|taken| {
            [1, 2].iter().all(|t| {
                taken
                    .waiting
                    .get(&format!("t{t}"))
                    .is_some_and(|waits| (waits.marked, waits.level) == last[t - 1])
            })
        });
        slots.free_key("x");
        slots.until(|taken| taken.keys.len() == 1);
        let held = slots.lock().keys.keys().next().cloned().unwrap();
        assert_eq!(held, format!("t{winner}"), "{first:?} then {last:?}");
        slots.free_key(&held);
        one.join().unwrap().unwrap();
        two.join().unwrap().unwrap();
    }
}

/// A check held for a build slot waits as `build_slot` on the pass's
/// host, holding a lane, with the cause; a new cause splits the row, and
/// the job's start ends it. Build and fix jobs take no build slot.
#[test]
fn a_job_held_for_a_build_slot_waits_as_build_slot_with_its_cause() {
    let kind = JobKind::Check;
    let jobs = Held::default();
    let slots = BuildSlots::new(1);
    let (store, clock) = store();
    store.start_yardd_run().unwrap();
    store.yardd_ticked().unwrap();
    let id = ticket(&store, "t", &[]).id;
    store.claim(id, HOLDER, LEASE).unwrap();
    let gate = gate(&jobs, &slots, &store, Duration::ZERO);

    slots.reserve("x", None);
    assert!(matches!(
        held_by(&gate, "k", kind, id),
        HeldBy::BuildSlot { cause: "full", .. }
    ));
    let open = store.open_wait(id).unwrap().unwrap();
    assert_eq!(open.reason, "build_slot", "{kind}");
    assert_eq!(open.cause.as_deref(), Some("full"));
    assert_eq!(open.host.as_deref(), Some("h"));
    assert!(open.holds_lane);

    clock.advance(Duration::from_secs(60));
    slots.free_key("x");
    slots.set_gauges(Some(reading(20_000, 10)));
    assert!(matches!(
        held_by(&gate, "k", kind, id),
        HeldBy::BuildSlot {
            cause: "guard_disk",
            ..
        }
    ));
    let rows = store.wait_rows(id).unwrap();
    let causes: Vec<_> = rows.iter().map(|row| row.cause.as_deref()).collect();
    assert_eq!(causes, [Some("full"), Some("guard_disk")], "{kind}");

    slots.set_gauges(Some(reading(20_000, 100)));
    gate.start(
        "k",
        &JobSpec {
            models: None,
            ticket: id,
            ..spec(kind)
        },
    )
    .unwrap();
    assert_eq!(store.open_wait(id).unwrap(), None, "{kind}");
}

/// worker.md 6b: a job slot kept for a ticket ahead names it and the
/// first key it is ahead on; a full cap names none. The slot goes by
/// claim, not by placement: here the order of the two differs.
#[test]
fn a_job_slot_kept_for_a_ticket_ahead_names_it_and_the_key() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(3);
    let [first, second, urgent] = [ids[0], ids[1], ids[2]];
    // Placed in the other order to their claims.
    for id in [urgent, second, first] {
        store
            .append_event(
                id,
                crate::dispatcher::PLACED,
                &serde_json::json!({ "host": "h" }),
            )
            .unwrap();
    }
    store
        .set_priority(
            urgent,
            crate::types::Priority::Urgent,
            "surveyor",
            Some("a user is down"),
        )
        .unwrap();
    let gate = gate(&jobs, &slots, &store, FOREVER);
    slots.reserve_job("x", None, other_job());
    let full = HeldBy::JobCap {
        ahead: None,
        placed: true,
        host: "h".to_string(),
    };
    for ticket in [second, first, urgent] {
        assert_eq!(
            held_by(&gate, &format!("b{}", ticket.0), JobKind::Build, ticket),
            full
        );
    }

    slots.free_key("x");
    assert_eq!(
        held_by(&gate, &format!("b{}", first.0), JobKind::Build, first),
        HeldBy::JobCap {
            ahead: Some((urgent, "priority")),
            placed: true,
            host: "h".to_string(),
        }
    );
    assert!(try_job(&gate, urgent));
    slots.free_key(&format!("b{}", urgent.0));
    assert_eq!(
        held_by(&gate, &format!("b{}", second.0), JobKind::Build, second),
        HeldBy::JobCap {
            ahead: Some((first, "claimed_earlier")),
            placed: true,
            host: "h".to_string(),
        }
    );
}

/// The keys a job rank is ahead on, first difference first.
#[test]
fn a_job_rank_is_ahead_on_its_first_difference() {
    let base = Rank {
        level: crate::types::Priority::Normal,
        not_fix: true,
        fixes_main_at: None,
        urgent_at: None,
        unmarked: true,
        unclaimed: false,
        claimed_at: Some(crate::types::Timestamp(1)),
        ticket: TicketId(1),
    };
    let behind = Rank {
        ticket: TicketId(2),
        ..base
    };
    let cases = [
        (
            Rank {
                level: crate::types::Priority::Urgent,
                claimed_at: Some(crate::types::Timestamp(9)),
                ..base
            },
            "priority",
        ),
        (
            Rank {
                not_fix: false,
                fixes_main_at: Some(crate::types::Timestamp(1)),
                ..base
            },
            "main_fix",
        ),
        (
            Rank {
                urgent_at: Some(crate::types::Timestamp(1)),
                ..base
            },
            "urgent_time",
        ),
        (
            Rank {
                unmarked: false,
                claimed_at: Some(crate::types::Timestamp(9)),
                ..base
            },
            "marked",
        ),
        (
            Rank {
                claimed_at: Some(crate::types::Timestamp(0)),
                ..base
            },
            "claimed_earlier",
        ),
        (base, "id"),
    ];
    for (ahead, key) in cases {
        assert_eq!(ahead.ahead_on(&behind), key);
    }
}
/// worker.md 6b: a slot free in this tick that went to a ticket ahead
/// explains the refusal of the one that asked after it, though no slot is
/// free by then. A ticket ranked above the one that took it is not
/// explained so, and a new tick forgets the grant.
#[test]
fn a_slot_taken_in_this_tick_by_a_ticket_ahead_names_it_to_the_one_refused_after() {
    let jobs = Held::default();
    let slots = BuildSlots::new(9);
    slots.set_job_caps(Some(1), Some(1));
    let (store, ids) = claimed(2);
    let [first, urgent] = [ids[0], ids[1]];
    store
        .set_priority(
            urgent,
            crate::types::Priority::Urgent,
            "surveyor",
            Some("a user is down"),
        )
        .unwrap();
    let gate = gate(&jobs, &slots, &store, FOREVER);
    let full = |ahead| HeldBy::JobCap {
        ahead,
        placed: true,
        host: "h".to_string(),
    };
    let key = |ticket: TicketId| format!("b{}", ticket.0);

    // The ticket behind asks first and takes the free slot: the one
    // ahead of it is refused, and no ticket it was outranked by took it.
    assert!(try_job(&gate, first));
    assert_eq!(
        held_by(&gate, &key(urgent), JobKind::Build, urgent),
        full(None)
    );
    // A new tick: the slot comes free, the one ahead takes it, and the
    // other, asking after it, finds the slot gone to a ticket ahead.
    slots.begin_tick();
    slots.free_key(&key(first));
    assert!(try_job(&gate, urgent));
    assert_eq!(
        held_by(&gate, &key(first), JobKind::Build, first),
        full(Some((urgent, "priority")))
    );
    // The next tick the slot was full for all of it.
    slots.begin_tick();
    assert_eq!(
        held_by(&gate, &key(first), JobKind::Build, first),
        full(None)
    );
}

/// DECISION-1102-1: a ticket marked for the asking host takes the next free
/// job slot ahead of an older unmarked waiter; a mark for another host gives
/// it no such place.
#[test]
fn a_ticket_marked_for_this_host_takes_the_next_free_job_slot() {
    let host = HOLDER.strip_prefix("run@").unwrap_or(HOLDER);
    for (mark, wins) in [(host, true), ("elsewhere", false)] {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let (store, ids) = claimed(3);
        let [running, older, newer] = [ids[0], ids[1], ids[2]];
        store.set_host_mark(newer, Some(mark), "test").unwrap();
        let gate = gate(&jobs, &slots, &store, FOREVER);
        let key = |ticket: TicketId| format!("b{}", ticket.0);
        assert!(try_job(&gate, running));
        // Both wait, the unmarked one the longer.
        assert!(!try_job(&gate, older));
        assert!(!try_job(&gate, newer));
        slots.begin_tick();
        slots.free_key(&key(running));
        // The unmarked one asks first and finds the slot kept for the
        // marked one, or takes it when that one is marked elsewhere.
        assert_eq!(try_job(&gate, older), !wins);
        assert_eq!(try_job(&gate, newer), wins);
        // General work proceeds once the marked one is done.
        slots.begin_tick();
        slots.free_key(&key(if wins { newer } else { older }));
        assert!(try_job(&gate, if wins { older } else { newer }));
    }
}

/// A job that wraps the one started under a gate, noting what the
/// ticket's open wait row is as the launch is made.
struct Peek<'a> {
    held: &'a Held,
    store: &'a Store,
    seen: Mutex<Vec<Option<crate::store::OpenWait>>>,
}

impl JobRunner for Peek<'_> {
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        let open = self.store.open_wait(spec.ticket).unwrap();
        self.seen.lock().unwrap().push(open);
        self.held.start(key, spec)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.held.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.held.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.held.wait(job)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.held.result(job)
    }
}

/// A job that wraps the one started under a gate, noting the `models`
/// override of each spec it is handed.
struct SeesModels<'a> {
    held: &'a Held,
    seen: Mutex<Vec<Option<JobKind>>>,
}

impl JobRunner for SeesModels<'_> {
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.seen.lock().unwrap().push(spec.models);
        self.held.start(key, spec)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.held.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.held.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.held.wait(job)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.held.result(job)
    }
}

/// A node's `models` override reaches the runner through the gate, so
/// the job walks the configured list and not its kind's.
#[test]
fn the_gate_forwards_a_node_s_models_override_to_the_runner() {
    let held = Held::default();
    let slots = Arc::new(BuildSlots::new(1));
    let (store, _) = store();
    let id = ticket(&store, "t", &[]).id;
    store.claim(id, HOLDER, LEASE).unwrap();
    let peek = SeesModels {
        held: &held,
        seen: Mutex::new(Vec::new()),
    };
    let gated = Gated {
        jobs: &peek,
        ..gate(&held, &slots, &store, FOREVER)
    };
    gated
        .start(
            "k",
            &JobSpec {
                models: Some(JobKind::Diagnose),
                ticket: id,
                ..spec(JobKind::Build)
            },
        )
        .unwrap();
    assert_eq!(
        peek.seen.lock().unwrap().as_slice(),
        [Some(JobKind::Diagnose)]
    );
}

/// worker.md 6b: the build slot's row ends when the slot is taken, not
/// when the launch that follows returns.
#[test]
fn the_build_slot_row_ends_when_the_slot_is_taken_not_when_the_launch_returns() {
    let held = Held::default();
    let slots = Arc::new(BuildSlots::new(1));
    slots.reserve("x", None);
    let (store, _) = store();
    store.start_yardd_run().unwrap();
    store.yardd_ticked().unwrap();
    let id = ticket(&store, "t", &[]).id;
    store.claim(id, HOLDER, LEASE).unwrap();
    let peek = Peek {
        held: &held,
        store: &store,
        seen: Mutex::new(Vec::new()),
    };
    let gated = Gated {
        jobs: &peek,
        ..gate(&held, &slots, &store, FOREVER)
    };
    let freer = {
        let slots = slots.clone();
        std::thread::spawn(move || {
            // The start is queued for the slot, so its wait is noted.
            slots.until_queued(1);
            slots.free_key("x");
        })
    };
    gated
        .start(
            "k",
            &JobSpec {
                models: None,
                ticket: id,
                ..spec(JobKind::Check)
            },
        )
        .unwrap();
    freer.join().unwrap();
    let rows = store.wait_rows(id).unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].reason, "build_slot");
    assert_eq!(
        peek.seen.lock().unwrap().as_slice(),
        [None],
        "the row was over before the launch"
    );
}

/// worker.md 6b: a build slot's wait that is noted after its ticket was
/// blocked, held or parked opens no row; one noted for a ticket that may
/// wait does.
#[test]
fn a_build_slot_wait_noted_for_a_ticket_that_stopped_waiting_opens_no_row() {
    let held = Held::default();
    let slots = Arc::new(BuildSlots::new(1));
    let (store, _) = store();
    store.start_yardd_run().unwrap();
    store.yardd_ticked().unwrap();
    let gated = gate(&held, &slots, &store, FOREVER);
    let blocked = ticket(&store, "blocked", &[]).id;
    let blocker = ticket(&store, "blocker", &[]).id;
    store.block(blocked, blocker).unwrap();
    let held_up = ticket(&store, "held", &[]).id;
    store.hold(held_up, &crate::store::Hold::Sighting).unwrap();
    let parked = ticket(&store, "parked", &[]).id;
    store
        .append_event(
            parked,
            "parked",
            &serde_json::json!({"reason": "nothing_built", "step": "build"}),
        )
        .unwrap();
    let waiting = ticket(&store, "waiting", &[]).id;

    for id in [blocked, held_up, parked, waiting] {
        gated.note_build_wait(id, &HeldBack::Full);
    }
    for id in [blocked, held_up, parked] {
        assert_eq!(store.wait_rows(id).unwrap(), [], "{id}");
    }
    assert_eq!(store.wait_rows(waiting).unwrap().len(), 1);
}

/// t-1509: a free slot goes to the equal build that began waiting first,
/// though a later one asks for it first (D-1509-1: a check between asks).
#[test]
fn a_free_slot_is_not_given_past_an_older_equal_build() {
    let slots = BuildSlots::new(1);
    slots.reserve("x", None);
    let small = need("small", 0, 0);
    assert!(slots.take("older", Duration::ZERO, &small).is_err());
    slots.free_key("x");
    let another = Need {
        ticket: Some(TicketId(2)),
        ..small.clone()
    };
    let later = slots.take("later", Duration::ZERO, &another);
    assert!(later.is_err(), "the later build took the slot: {later:?}");
    assert_eq!(slots.take("older", Duration::ZERO, &small), Ok(1));
}
