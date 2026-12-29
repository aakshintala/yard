//! Stopped tickets in the shared sweep (roles.md section 3, "The shared
//! sweep"; t-2203).

use super::role_sweeps::{
    CHEAP, NORMAL, alert, batch, boundary, brief, end, entry, later, model, remind, shared, sweep,
};
use super::*;
use crate::ports::clock::Clock;
use crate::ports::job_runner::{JobKind, JobState};
use crate::store::Declare;
use crate::types::{Priority, Timestamp};

fn stopped(h: &Harness, name: &str, reason: &str) -> (TicketId, i64) {
    let t = ticket(&h.store, name, &[]).id;
    (t, h.park_saying(t, reason))
}

fn unpark(h: &Harness, t: TicketId) {
    h.store.append_event(t, "unparked", &json!({})).unwrap();
}

fn urgent(h: &Harness, t: TicketId) {
    h.store
        .set_priority(t, Priority::Urgent, "owner", Some("main is red"))
        .unwrap();
}

#[test]
fn stops_reminders_and_alerts_share_a_run_that_leaves_out_what_was_lifted() {
    let h = shared("", 10);
    let (kept, seq) = stopped(&h, "kept", "job_failed");
    let (lifted, _) = stopped(&h, "lifted", "job_failed");
    let (closed, _) = stopped(&h, "closed", "round_limit");
    let wait = h.store.stop_sweep_wait(kept).unwrap().unwrap();
    assert_eq!((wait.since, wait.at), (1_000, 900_000));
    let reminder = remind(&h, "water");
    let (_, post) = alert(&h, "stall");
    assert!(h.tick().is_empty());
    assert!(h.rows().is_empty(), "{:?}", h.rows());
    unpark(&h, lifted);
    h.store.close_ticket(closed).unwrap();
    let [id] = boundary(&h).try_into().unwrap();
    assert!(h.row(id).subject.starts_with("due:S-"));
    assert!(h.store.stop_sweep_wait(kept).unwrap().is_none());
    assert!(h.store.stop_sweep_wait(lifted).unwrap().is_none());
    assert_eq!(h.row(id).wake_reason.as_deref(), Some("sweep"));
    let brief = brief(&h, 0);
    for shown in [
        format!("Stopped ticket {kept} "),
        format!("Park E-{seq}"),
        reminder.name(),
        format!("P-{post}"),
    ] {
        assert!(brief.contains(&shown), "{shown}: {brief}");
    }
    for gone in [lifted, closed] {
        assert!(!brief.contains(&format!("Stopped ticket {gone} ")));
    }
}

#[test]
fn a_batch_whose_stops_were_all_lifted_starts_no_session() {
    let h = shared("", 10);
    let (t, _) = stopped(&h, "one", "job_failed");
    unpark(&h, t);
    assert!(boundary(&h).is_empty());
    assert!(h.rows().is_empty());
    // Lifted between the freeze and the launch.
    let (t, _) = stopped(&h, "two", "job_failed");
    h.clock.advance(15 * Duration::from_secs(60));
    h.store.sweep_roles().unwrap();
    assert_eq!(h.rows().len(), 1);
    let wait = h.store.stop_sweep_wait(t).unwrap().unwrap();
    assert_eq!((wait.since, wait.at), (900_000, 1_800_000));
    unpark(&h, t);
    assert!(h.store.stop_sweep_wait(t).unwrap().is_none());
    assert!(h.tick().is_empty());
    assert!(h.jobs.started().is_empty());
}

#[test]
fn an_urgent_or_denied_stop_starts_at_once() {
    let h = shared("", 10);
    let t = ticket(&h.store, "urgent", &[]).id;
    urgent(&h, t);
    let seq = h.park(t);
    let (_, denied) = stopped(&h, "denied", "denied");
    // One that waits starts when its ticket is made urgent.
    let (raised, waited) = stopped(&h, "raised", "job_failed");
    assert_eq!(h.rows().len(), 2);
    urgent(&h, raised);
    let subjects: Vec<String> = h.rows().into_iter().map(|row| row.subject).collect();
    assert_eq!(
        subjects,
        [seq, denied, waited].map(|seq| format!("park:{seq}"))
    );
}

#[test]
fn a_stop_made_urgent_after_the_freeze_leaves_its_part_and_starts_alone() {
    let h = shared("", 10);
    let (raised, seq) = stopped(&h, "raised", "job_failed");
    let (kept, _) = stopped(&h, "kept", "job_failed");
    h.clock.advance(15 * Duration::from_secs(60));
    h.store.sweep_roles().unwrap();
    let [part] = h.rows().try_into().unwrap();
    urgent(&h, raised);
    let held = h.store.current_sweep_items(batch(&h, part.id)).unwrap();
    let names: Vec<String> = held.iter().map(|item| item.name()).collect();
    assert_eq!(names, [kept.to_string()]);
    let subjects: Vec<String> = h.rows().into_iter().map(|row| row.subject).collect();
    assert_eq!(subjects, [part.subject, format!("park:{seq}")]);
}

#[test]
fn with_the_sweep_off_a_stop_starts_at_once_and_a_waiting_one_starts_too() {
    let mut h = shared("", 10);
    let (_, waited) = stopped(&h, "one", "job_failed");
    assert!(h.tick().is_empty());
    sweep(&mut h, 0, 10);
    let [id] = h.tick().try_into().unwrap();
    assert_eq!(h.row(id).subject, format!("park:{waited}"));
    let (_, seq) = stopped(&h, "two", "job_failed");
    assert_eq!(h.rows().last().unwrap().subject, format!("park:{seq}"));
}

#[test]
fn a_failed_run_returns_a_stop_and_a_second_clean_one_ends_the_returns() {
    let h = shared("", 10);
    let (t, _) = stopped(&h, "one", "round_limit");
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    let mut runs = boundary(&h);
    h.tick();
    for _ in 0..5 {
        runs.extend(later(&h, 15));
        h.tick();
    }
    // The failed one, then two clean ones that leave it stopped.
    assert_eq!(runs.len(), 3, "{:?}", h.rows());
    for n in 0..3 {
        assert!(brief(&h, n).contains(&format!("Stopped ticket {t} ")));
    }
    assert!(h.store.parked(t).unwrap());
    // A new stop of the ticket waits for a sweep again.
    unpark(&h, t);
    h.park_saying(t, "round_limit");
    assert_eq!(later(&h, 15).len(), 1);
}

#[test]
fn a_takers_note_handles_only_the_current_stop_for_the_sweep() {
    let h = shared("", 10);
    h.jobs.hold(true);
    let t = ticket(&h.store, "one", &[]).id;
    h.store.note(t, ROLE, "Earlier guidance", None).unwrap();
    h.park_saying(t, "job_failed");
    let [id] = boundary(&h).try_into().unwrap();
    let declare = || {
        h.store
            .declare_activation_end(id, &Declare::Settled, "looked")
    };
    let refused = declare().unwrap_err().to_string();
    assert!(refused.contains(&t.to_string()), "{refused}");
    assert!(refused.contains("yard note"), "{refused}");
    h.store.note(t, "surveyor", "Another role", None).unwrap();
    assert!(declare().is_err());
    h.store.note(t, ROLE, "Leave this stopped", None).unwrap();
    declare().unwrap();
    end(&h, id, true);
    assert!(h.store.parked(t).unwrap());
    for next in later(&h, 15) {
        if h.row(next).subject.starts_with("due:S-") {
            let held = h.store.current_sweep_items(batch(&h, next)).unwrap();
            assert!(!held.iter().any(|item| item.name() == t.to_string()));
        }
    }

    unpark(&h, t);
    h.park_saying(t, "job_failed");
    let [next] = later(&h, 15).try_into().unwrap();
    assert!(
        h.store
            .declare_activation_end(next, &Declare::Settled, "looked")
            .is_err()
    );
}

#[test]
fn a_stop_during_a_run_waits_for_the_next_and_a_repeat_takes_its_place() {
    let h = shared("", 10);
    h.jobs.hold(true);
    stopped(&h, "one", "round_limit");
    let [first] = boundary(&h).try_into().unwrap();
    let (t, _) = stopped(&h, "two", "round_limit");
    let newest = h.park_saying(t, "round_limit");
    assert_eq!(h.rows().len(), 1);
    end(&h, first, true);
    let [next] = later(&h, 15).try_into().unwrap();
    let held = h.store.current_sweep_items(batch(&h, next)).unwrap();
    assert_eq!(held.len(), 2, "{held:?}");
    assert!(brief(&h, 1).contains(&format!("Park E-{newest}")));
}

#[test]
fn stops_past_the_member_limit_get_a_second_run_and_each_records_its_cost() {
    let h = shared("", 2);
    h.jobs.use_usage(Usage {
        cost_usd: Some(0.5),
        ..Usage::default()
    });
    for name in ["one", "two", "three"] {
        stopped(&h, name, "job_failed");
    }
    let mut runs = boundary(&h);
    for _ in 0..3 {
        runs.extend(h.tick());
    }
    let costs: Vec<(i64, f64)> = runs
        .iter()
        .map(|id| {
            let cost = h.store.activation_sweep_cost(&h.row(*id)).unwrap().unwrap();
            (cost.members, cost.cost_usd)
        })
        .collect();
    assert_eq!(costs, [(2, 0.5), (1, 0.5)]);
    assert_eq!(
        h.row(runs[0]).wake_reason.as_deref(),
        Some("park.job_failed")
    );
}

#[test]
fn stops_past_the_subject_budget_get_a_second_run() {
    let h = shared("subject_max_bytes = 2000\n", 10);
    for name in ["one", "two"] {
        let t = ticket(&h.store, name, &[]).id;
        let payload = json!({"reason": "job_failed", "detail": "x".repeat(900)});
        h.store.append_event(t, "parked", &payload).unwrap();
    }
    let mut runs = boundary(&h);
    for _ in 0..3 {
        runs.extend(h.tick());
    }
    assert_eq!(runs.len(), 2, "{:?}", h.rows());
}

#[test]
fn a_stop_takes_the_cheaper_model_only_when_every_key_names_it() {
    let failed = entry("park.job_failed", CHEAP);
    for (table, expected) in [
        (failed.clone() + &entry("reminder", CHEAP), CHEAP),
        (failed, NORMAL),
        (entry("reminder", CHEAP), NORMAL),
    ] {
        let h = shared(&table, 10);
        stopped(&h, "one", "job_failed");
        remind(&h, "water");
        let [id] = boundary(&h).try_into().unwrap();
        assert!(model(&h, id).starts_with(expected), "{table}");
    }
}

#[test]
fn a_run_hands_one_stop_up_by_its_ticket() {
    let table = entry("park.job_failed", CHEAP);
    let h = shared(&table, 10);
    h.jobs.hold(true);
    let (kept, _) = stopped(&h, "one", "job_failed");
    let (hard, _) = stopped(&h, "two", "job_failed");
    let [id] = boundary(&h).try_into().unwrap();
    h.store
        .hand_up_members(id, "Which design.", &[hard.to_string()])
        .unwrap();
    unpark(&h, kept);
    let mut next = h.tick();
    end(&h, id, true);
    next.extend(h.tick());
    let [next] = next.try_into().unwrap();
    assert!(model(&h, next).starts_with(NORMAL));
    assert!(brief(&h, 1).contains(&format!("Stopped ticket {hard} ")));
    assert!(!brief(&h, 1).contains(&format!("Stopped ticket {kept} ")));
}

#[test]
fn an_old_takers_note_does_not_cancel_a_park_moved_back() {
    let h = shared("", 10);
    let (t, seq) = stopped(&h, "moved back", "job_failed");
    h.store.note(t, ROLE, "Earlier note", None).unwrap();
    h.store
        .move_park(t, "owner", "chief", Some("theirs"), || Ok(()))
        .unwrap();
    h.store
        .move_park(t, ROLE, "chief", Some("back"), || Ok(()))
        .unwrap();
    let [id] = boundary(&h).try_into().unwrap();
    assert!(brief(&h, 0).contains(&format!("Park E-{seq}")));
    assert!(
        h.store
            .current_sweep_items(batch(&h, id))
            .unwrap()
            .iter()
            .any(|item| item.name() == t.to_string())
    );
}

#[test]
fn a_moved_stop_leaves_the_sweep_and_one_moved_in_waits_for_it() {
    let h = shared("", 10);
    let (away, _) = stopped(&h, "away", "job_failed");
    let (back, seq) = stopped(&h, "back", "job_failed");
    for (t, to) in [(away, "owner"), (back, "owner"), (back, ROLE)] {
        h.store
            .move_park(t, to, "chief", Some("theirs"), || Ok(()))
            .unwrap();
    }
    assert!(h.rows().is_empty(), "{:?}", h.rows());
    let [id] = boundary(&h).try_into().unwrap();
    let held = h.store.current_sweep_items(batch(&h, id)).unwrap();
    assert_eq!(held.len(), 1, "{held:?}");
    assert!(brief(&h, 0).contains(&format!("Park E-{seq}")));
}

#[test]
fn a_frozen_stop_moved_to_another_role_shows_the_new_roles_sweep() {
    let h = shared(
        "[roles.other]\ncharter = {CHARTER}\nmodel = { model = \"model-a\", effort = \"medium\", family = \"family-a\" }\n",
        10,
    );
    let (t, _) = stopped(&h, "moved while frozen", "job_failed");
    h.clock.advance(15 * Duration::from_secs(60));
    h.store.sweep_roles().unwrap();
    // Keep the first role's frozen part unlaunched while the new taker waits.
    h.store
        .move_park(t, "other", "chief", Some("theirs"), || Ok(()))
        .unwrap();
    let wait = h.store.stop_sweep_wait(t).unwrap().unwrap();
    assert_eq!((wait.since, wait.at), (901_000, 1_800_000));
    h.clock.advance(15 * Duration::from_secs(60));
    h.store.sweep_roles().unwrap();
    let wait = h.store.stop_sweep_wait(t).unwrap().unwrap();
    assert_eq!((wait.since, wait.at), (901_000, 1_800_000));
}

#[test]
fn a_run_gets_the_lessons_of_its_stops_reasons() {
    let h = shared("", 10);
    let evidence = h.post("owner", "surveyor", PostKind::Post, None);
    let lesson = |reason: &str| {
        let new = NewLesson {
            role: ROLE.to_string(),
            kind: LessonKind::Fact,
            scopes: vec![format!("park:{reason}")],
            evidence: format!("P-{evidence}"),
            text: format!("on {reason}, read the log"),
            replaces: None,
        };
        h.store.add_lesson(&new, 8000).unwrap().id
    };
    let (failed, limit, _other) = (
        lesson("job_failed"),
        lesson("round_limit"),
        lesson("ci_failed"),
    );
    stopped(&h, "one", "job_failed");
    stopped(&h, "two", "round_limit");
    let [id] = boundary(&h).try_into().unwrap();
    assert_eq!(h.row(id).lessons_applied, vec![failed, limit]);
    // The improve report lists both parks under the run.
    let period = crate::store::ImprovePeriod {
        since: Timestamp(0),
        now: h.clock.now(),
        report: None,
    };
    let parks = h.store.improve_parks(ROLE, &period).unwrap();
    assert_eq!(parks.len(), 2, "{parks:?}");
    assert!(parks.iter().all(|line| line.contains(&format!("A-{id}"))));
    assert_eq!(h.row(id).wake_reason.as_deref(), Some("sweep"));
}
