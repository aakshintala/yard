//! Patient members of the shared sweep, which start no run by themselves
//! until their hour (roles.md section 3, "The shared sweep"; t-3016).

use super::role_sweeps::{CHEAP, NORMAL, alert, brief, entry, model, remind, shared};
use super::*;
use crate::store::Commitment;
use crate::types::Priority;

const MINUTE: Duration = Duration::from_secs(60);
const QUARTER: i64 = 15 * 60_000;

/// [`shared`] with patient members waiting up to `patient` minutes, at
/// the second boundary less two minutes: `in:2m` added now fires on it.
fn patient(table: &str, patient: u64) -> Harness {
    let mut h = shared(table, 10);
    set_patient(&mut h, patient);
    h.clock
        .advance(Duration::from_millis(QUARTER as u64 - 2 * 60_000 - 1_000));
    h
}

fn set_patient(h: &mut Harness, patient: u64) {
    h.config.sweep.patient_minutes = patient;
    let (spare, _) = crate::store::testing::store();
    let store = std::mem::replace(&mut h.store, spare);
    h.store = store.with_routing(h.config.park_routing());
}

/// Go to the next boundary, fire what is due and tick until nothing more
/// starts.
fn next(h: &Harness) -> Vec<i64> {
    let wait = QUARTER - h.store.now().0.rem_euclid(QUARTER);
    h.clock.advance(Duration::from_millis(wait as u64));
    h.store.fire_due().unwrap();
    let mut started = h.tick();
    for id in h.tick() {
        started.push(id);
    }
    started
}

/// Assert that the next `quiet` boundaries start nothing, then the run of
/// the one after.
fn starts_after(h: &Harness, quiet: usize) -> i64 {
    for n in 0..quiet {
        assert!(next(h).is_empty(), "boundary {n}");
    }
    let [id] = next(h).try_into().unwrap();
    id
}

fn has(h: &Harness, n: usize, one: &Commitment) -> bool {
    brief(h, n).contains(&one.name())
}

#[test]
fn a_lone_plain_reminder_starts_a_run_after_an_hour_and_not_before() {
    let h = patient("", 60);
    let one = remind(&h, "water");
    // Fired at the first boundary; three more start nothing.
    starts_after(&h, 4);
    assert_eq!(h.store.now().0, 5 * QUARTER);
    assert!(has(&h, 0, &one));
}

#[test]
fn a_patient_reminder_joins_the_run_a_stopped_ticket_starts() {
    let h = patient(&entry("reminder", CHEAP), 60);
    let (plain, marked) = (remind(&h, "water"), remind(&h, "judge"));
    h.store.mark_commitment(marked.id, true).unwrap();
    assert!(next(&h).is_empty());
    let stopped = ticket(&h.store, "stopped", &[]).id;
    h.park(stopped);
    // The part is on the role's model, so the marked one joins it too.
    let id = starts_after(&h, 0);
    assert!(model(&h, id).starts_with(NORMAL));
    assert!(has(&h, 0, &plain) && has(&h, 0, &marked));
    assert!(brief(&h, 0).contains(&format!("Stopped ticket {stopped} ")));
}

#[test]
fn each_prompt_member_alone_starts_a_run_at_the_next_boundary() {
    let prompt: [fn(&Harness); 4] = [
        |h| {
            h.park(ticket(&h.store, "stopped", &[]).id);
        },
        |h| {
            h.post("surveyor", ROLE, PostKind::Post, None);
        },
        |h| {
            let about = ticket(&h.store, "landed", &[]).id;
            let trigger = format!("ticket:{about}:closed");
            h.store
                .add_commitment(ROLE, &trigger, "follow up", 30)
                .unwrap();
            h.store.close_ticket(about).unwrap();
        },
        // An alert with no key this list knows.
        |h| {
            alert(h, "stall");
        },
    ];
    for (n, add) in prompt.iter().enumerate() {
        let h = patient("", 60);
        add(&h);
        assert_eq!(next(&h).len(), 1, "case {n}");
    }
}

#[test]
fn a_cpu_alert_alone_waits_its_hour() {
    let h = patient("[alerts]\nyardd = \"flywheel\"\n", 60);
    h.clock.advance(2 * MINUTE);
    h.store.condition_open("yardd:cpu", Some("busy")).unwrap();
    assert!(h.store.condition_alert("yardd:cpu", 0, None).unwrap());
    starts_after(&h, 3);
    assert!(brief(&h, 0).contains("yardd:cpu"), "{}", brief(&h, 0));
}

#[test]
fn a_marked_patient_reminder_makes_no_part_beside_a_cheaper_one_before_its_hour() {
    let h = patient(&(entry("reminder", CHEAP) + &entry("alert", CHEAP)), 60);
    let (first, second) = (remind(&h, "judge"), remind(&h, "rule"));
    for one in [&first, &second] {
        h.store.mark_commitment(one.id, true).unwrap();
    }
    assert!(next(&h).is_empty());
    alert(&h, "stall");
    let cheap = starts_after(&h, 0);
    assert!(model(&h, cheap).starts_with(CHEAP));
    assert!(!has(&h, 0, &first) && !has(&h, 0, &second));
    // The alert returns until handled; the two still wait from the first
    // boundary, and share one part an hour after it.
    let mut runs = Vec::new();
    while h.store.now().0 < 5 * QUARTER {
        for id in next(&h) {
            runs.push((h.store.now().0, id));
        }
    }
    let own: Vec<_> = runs
        .iter()
        .filter(|(_, id)| model(&h, *id).starts_with(NORMAL))
        .collect();
    assert_eq!(own.len(), 1, "{runs:?}");
    assert_eq!(own[0].0, 5 * QUARTER);
    let n = h.jobs.started().len() - 1;
    assert!(has(&h, n, &first) && has(&h, n, &second));
}

#[test]
fn a_waiting_reminder_is_prompt_once_its_ticket_presses() {
    let h = patient("", 60);
    let about = ticket(&h.store, "about", &[]).id;
    let one = h
        .store
        .add_commitment_about(about, "in:2m", || {
            h.store.add_commitment(ROLE, "in:2m", "look", 30)
        })
        .unwrap();
    assert!(next(&h).is_empty());
    assert!(next(&h).is_empty());
    h.store
        .set_priority(about, Priority::Urgent, "owner", Some("main is red"))
        .unwrap();
    starts_after(&h, 0);
    assert!(has(&h, 0, &one));

    // Parked, with a park the owner takes.
    let h = patient("", 60);
    let about = ticket(&h.store, "about", &[]).id;
    let one = h
        .store
        .add_commitment_about(about, "in:2m", || {
            h.store.add_commitment(ROLE, "in:2m", "look", 30)
        })
        .unwrap();
    assert!(next(&h).is_empty());
    let park = json!({"step": "build", "reason": "job_failed", "for": "owner"});
    h.store.append_event(about, "parked", &park).unwrap();
    starts_after(&h, 0);
    assert!(has(&h, 0, &one));
    assert!(!brief(&h, 0).contains("### Stopped"), "{}", brief(&h, 0));
}

#[test]
fn a_restart_keeps_the_wait_and_so_does_a_repeat_fire() {
    let mut h = patient("", 60);
    let every = h
        .store
        .add_repeating_commitment(ROLE, "every:1h", "look", 30, Some(1_000_000))
        .unwrap();
    // It first fires for the fifth boundary from here, and again while it
    // waits.
    for _ in 0..6 {
        assert!(next(&h).is_empty());
    }
    restart_yardd(&h);
    set_patient(&mut h, 60);
    // An hour after the first fire, at the ninth boundary.
    starts_after(&h, 2);
    assert_eq!(h.store.now().0, 9 * QUARTER);
    assert!(has(&h, 0, &every));
}

#[test]
fn a_member_a_run_left_is_prompt() {
    let h = patient("", 60);
    remind(&h, "water");
    // The run ends without closing it.
    starts_after(&h, 4);
    starts_after(&h, 0);
}

#[test]
fn an_on_time_reminder_its_run_left_is_prompt() {
    let h = patient("", 60);
    h.store
        .add_commitment_on_time(ROLE, "in:1m", "the deadline", 30, false)
        .unwrap();
    h.clock.advance(MINUTE);
    h.store.fire_due().unwrap();
    assert_eq!(h.tick().len(), 1);
    h.tick();
    starts_after(&h, 0);
}

#[test]
fn a_reminder_a_reminder_batchs_run_left_is_prompt() {
    let h = patient("", 60);
    remind(&h, "water");
    assert!(next(&h).is_empty());
    // As before the upgrade: a batch of its own, on a ten-minute boundary.
    h.clock.advance(5 * MINUTE);
    h.store.sweep_reminders().unwrap();
    assert_eq!(h.tick().len(), 1);
    h.tick();
    starts_after(&h, 0);
}

#[test]
fn zero_and_a_wait_shorter_than_a_boundary_start_it_at_once() {
    for minutes in [0, 5] {
        let h = patient("", minutes);
        remind(&h, "water");
        assert_eq!(next(&h).len(), 1, "{minutes}");
    }
}
