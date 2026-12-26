//! Timed reminders sharing a sweep's run (roles.md section 2a).

use super::*;
use crate::ports::job_runner::{JobKind, JobState};
use crate::store::{Commitment, CommitmentState};

const MINUTE: Duration = Duration::from_secs(60);

fn add(h: &Harness, trigger: &str, text: &str) -> Commitment {
    h.store.add_commitment(ROLE, trigger, text, 30).unwrap()
}

/// Let `minutes` pass, fire what is due and tick once.
fn later(h: &Harness, minutes: u32) -> Vec<i64> {
    h.clock.advance(minutes * MINUTE);
    h.store.fire_due().unwrap();
    h.tick()
}

/// The subject of the brief of the last job started.
fn brief(h: &Harness) -> String {
    let brief = h.jobs.started().last().unwrap().brief.clone();
    section(&brief, "Subject").to_string()
}

fn done(h: &Harness, commitment: &Commitment) {
    h.store
        .close_commitment(commitment.id, CommitmentState::Done, None)
        .unwrap();
}

#[test]
fn three_reminders_of_one_sweep_share_a_run_and_on_time_starts_its_own() {
    let h = harness("");
    let three = ["water", "feed", "weed"].map(|text| add(&h, "in:2m", text));
    let urgent = h
        .store
        .add_commitment_on_time(ROLE, "in:2m", "the deadline", 30, false)
        .unwrap();

    // Before the boundary only the --on-time one starts a run.
    let [own] = later(&h, 4).try_into().unwrap();
    assert_eq!(h.row(own).subject, format!("due:{}", urgent.id));
    assert!(!brief(&h).contains("water"), "{}", brief(&h));
    done(&h, &urgent);

    let [shared] = later(&h, 6).try_into().unwrap();
    assert!(h.row(shared).subject.starts_with("due:R-"));
    let brief = brief(&h);
    for one in &three {
        assert!(
            brief.contains(&format!(
                "{} when {}",
                one.name(),
                crate::store::shown_trigger(&one.trigger)
            )),
            "{brief}"
        );
    }
    assert!(!brief.contains("the deadline"), "{brief}");
    assert_eq!(h.rows().len(), 2);
}

#[test]
fn a_reminder_left_open_returns_alone_after_a_failed_run_and_a_restart() {
    let h = harness("");
    let closed = add(&h, "in:2m", "water");
    let open = add(&h, "in:2m", "feed");
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    assert!(later(&h, 4).is_empty());
    h.jobs.hold(true);
    let [first] = later(&h, 6).try_into().unwrap();
    done(&h, &closed);
    h.jobs.hold(false);
    // The end starts no restart of its own: the reminder waits.
    assert!(h.tick().is_empty());
    assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));

    restart_yardd(&h);
    assert!(h.tick().is_empty());
    let [next] = later(&h, 10).try_into().unwrap();
    assert!(!h.row(next).resumed);
    let brief = brief(&h);
    assert!(brief.contains(&format!("{} when", open.name())), "{brief}");
    assert!(
        !brief.contains(&format!("{} when", closed.name())),
        "{brief}"
    );
}

#[test]
fn a_second_clean_run_leaving_an_at_reminder_open_ends_its_returns() {
    let h = harness("");
    let open = add(&h, "in:2m", "water");
    assert!(later(&h, 4).is_empty());
    let [first] = later(&h, 6).try_into().unwrap();
    assert!(h.tick().is_empty());
    assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
    let [second] = later(&h, 10).try_into().unwrap();
    assert!(h.tick().is_empty());
    assert_eq!(h.row(second).end_reason, Some(EndReason::Unsettled));
    for _ in 0..3 {
        assert!(later(&h, 10).is_empty());
    }
    let state = h.store.commitment(open.id).unwrap().state;
    assert_eq!(state, CommitmentState::Fired);
}

#[test]
fn an_every_fire_is_delivered_by_a_clean_run_and_returns_after_a_failed_one() {
    let h = harness("");
    h.store
        .add_repeating_commitment(ROLE, "every:1h", "look at the queue", 30, Some(1))
        .unwrap();
    assert!(later(&h, 61).is_empty());
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    let [_] = later(&h, 9).try_into().unwrap();
    assert!(h.tick().is_empty());
    let [clean] = later(&h, 10).try_into().unwrap();
    assert!(h.tick().is_empty());
    assert_eq!(h.row(clean).end_reason, Some(EndReason::Settled));
    assert!(later(&h, 10).is_empty());
    // The next period's fire.
    assert!(later(&h, 60).is_empty());
    assert_eq!(later(&h, 10).len(), 1);
}

/// A second fire before the sweep, as after `yardd` was down, does not move
/// the first one past the boundary it was due at.
#[test]
fn an_every_fire_keeps_the_wait_of_one_not_yet_swept() {
    let h = harness("");
    h.clock.advance(9 * MINUTE);
    h.store
        .add_repeating_commitment(ROLE, "every:1h", "look at the queue", 30, Some(2))
        .unwrap();
    h.clock.advance(60 * MINUTE);
    h.store.fire_due().unwrap();
    // The second fire comes half a minute after a boundary.
    h.clock.advance(61 * MINUTE + MINUTE / 2);
    h.store.fire_due().unwrap();
    assert_eq!(h.tick().len(), 1);
}

/// The return after a failed run does not move a fire that came during it.
#[test]
fn a_failed_run_keeps_the_wait_of_an_every_fire_that_came_during_it() {
    let h = harness("");
    h.clock.advance(9 * MINUTE);
    h.store
        .add_repeating_commitment(ROLE, "every:1h", "look at the queue", 30, Some(2))
        .unwrap();
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    h.jobs.hold(true);
    assert!(later(&h, 60).is_empty());
    let [first] = later(&h, 2).try_into().unwrap();
    h.clock.advance(58 * MINUTE);
    h.store.fire_due().unwrap();
    // The run ends just after the boundary the second fire was due at.
    h.clock.advance(2 * MINUTE);
    h.jobs.hold(false);
    let started = [h.tick(), h.tick()].concat();
    assert!(
        h.row(first)
            .end_reason
            .is_some_and(|why| why != EndReason::Settled)
    );
    assert_eq!(started.len(), 1);
}

#[test]
fn an_on_time_reminder_left_open_joins_the_next_sweep() {
    let h = harness("");
    h.store
        .add_commitment_on_time(ROLE, "in:2m", "the deadline", 30, false)
        .unwrap();
    let [own] = later(&h, 4).try_into().unwrap();
    assert!(h.tick().is_empty());
    assert_eq!(h.row(own).end_reason, Some(EndReason::Unsettled));
    let [shared] = later(&h, 6).try_into().unwrap();
    assert!(h.row(shared).subject.starts_with("due:R-"));
}

/// The whole brief, not only its subject, gives no reminder but the batch's;
/// a met one not yet listed is still told.
#[test]
fn a_batch_brief_names_no_live_reminder_outside_the_batch() {
    let mut h = harness("");
    let spent = add(&h, "in:2m", "exhausted words");
    assert!(later(&h, 4).is_empty());
    for minutes in [6, 10] {
        assert_eq!(later(&h, minutes).len(), 1);
        assert!(h.tick().is_empty());
    }
    let closing = ticket(&h.store, "one", &[]).id;
    let open = ticket(&h.store, "two", &[]).id;
    let met = add(&h, &format!("ticket:{closing}:parked"), "met words");
    let event = add(&h, &format!("ticket:{open}:closed"), "event words");
    // One the role itself added in an earlier run is a headline elsewhere.
    let earlier = h.rows()[0].id;
    h.writing(Some(earlier));
    let future = add(&h, "in:5h", "future words");
    h.writing(None);
    h.store
        .append_event(closing, "merge.done", &json!({"pr": 1, "commit": "c"}))
        .unwrap();
    h.store.close_ticket(closing).unwrap();
    let due = add(&h, "in:2m", "due words");
    assert!(later(&h, 4).is_empty());
    let [_] = later(&h, 6).try_into().unwrap();

    let whole = h.jobs.started().last().unwrap().brief.clone();
    assert!(section(&whole, "Subject").contains("due words"), "{whole}");
    assert!(whole.contains(&format!("{} when", due.name())), "{whole}");
    assert!(
        section(&whole, "Commitments").contains(&format!("- {} (met", met.name())),
        "{whole}"
    );
    for (other, words) in [
        (&spent, "exhausted words"),
        (&event, "event words"),
        (&future, "future words"),
    ] {
        assert!(!whole.contains(words), "{words}: {whole}");
        assert!(
            !whole.contains(&format!("{} ", other.name())),
            "{}: {whole}",
            other.name()
        );
    }
}

/// Reminders a brief has no room for leave the batch: each is shown whole in
/// a later run, and only the runs that showed it count as its deliveries.
#[test]
fn reminders_over_the_subject_budget_wait_for_the_next_sweep_uncounted() {
    let h = harness("subject_max_bytes = 512\n");
    let text = |n: usize| format!("{n}{}", "x".repeat(299));
    let every = h
        .store
        .add_repeating_commitment(ROLE, "every:4h", &text(0), 30, Some(4))
        .unwrap();
    h.clock.advance(238 * MINUTE);
    let shots = [1, 2].map(|n| add(&h, "in:2m", &text(n)));
    let all = [&shots[0], &shots[1], &every];
    let mut shown = [0; 3];
    for sweep in 0..8 {
        let started = later(&h, if sweep == 0 { 12 } else { 10 });
        if started.is_empty() {
            continue;
        }
        assert_eq!(started.len(), 1);
        let brief = brief(&h);
        let listed: Vec<usize> = (0..3)
            .filter(|n| brief.contains(&format!("{} ", all[*n].name())))
            .collect();
        assert_eq!(listed.len(), 1, "{brief}");
        assert!(brief.contains(&all[listed[0]].text), "{brief}");
        assert!(!brief.contains("left out"), "{brief}");
        shown[listed[0]] += 1;
        if sweep < 3 {
            // All three are shown once before any is shown again.
            assert_eq!(shown[listed[0]], 1, "{shown:?}");
        }
        assert!(h.tick().is_empty());
    }
    // An `at:` or `in:` one returns once after a clean run; an `every:` fire
    // is delivered by its first.
    assert_eq!(shown, [2, 2, 1]);
}

/// One passed over keeps its own wait, not its batch's boundary: newer ones
/// swept while its batch was queued do not get ahead of it.
#[test]
fn a_reminder_passed_over_twice_stays_ahead_of_newer_ones() {
    let h = harness("");
    let sweep = |minutes: u32| {
        h.clock.advance(minutes * MINUTE);
        h.store.fire_due().unwrap();
        h.store.sweep_reminders().unwrap();
    };
    let listed = |batch: i64| -> Vec<i64> {
        let members = h.store.current_reminders(batch).unwrap();
        members.iter().map(|one| one.id).collect()
    };
    let old = add(&h, "in:2m", "old").id;
    sweep(4);
    sweep(6);
    let new = add(&h, "in:2m", "new").id;
    sweep(4);
    sweep(6);
    assert_eq!((listed(1), listed(2)), (vec![old], vec![new]));

    // The first batch starts only now, after the second was made.
    h.store.leave_to_next_sweep(1, &[old]).unwrap();
    sweep(10);
    assert_eq!(listed(3), [old]);
    h.store.leave_to_next_sweep(2, &[new]).unwrap();
    h.store.leave_to_next_sweep(3, &[old]).unwrap();
    sweep(10);
    assert_eq!(listed(4), [old, new]);
}

/// After a compaction the batch's list is put back whole: no other part of
/// the brief has it.
#[test]
fn restore_puts_a_batch_back_whole() {
    let h = harness("");
    let all: Vec<Commitment> = (0..15)
        .map(|n| add(&h, "in:2m", &format!("{n}{}", "x".repeat(380))))
        .collect();
    h.jobs.hold(true);
    assert!(later(&h, 4).is_empty());
    let [run] = later(&h, 6).try_into().unwrap();
    let text = h.restore(run, "m1");
    for one in &all {
        assert!(
            text.contains(&format!(
                "{} when {}: {}",
                one.name(),
                crate::store::shown_trigger(&one.trigger),
                one.text
            )),
            "{}: {text}",
            one.name()
        );
    }
}

/// D-1476-1: `--on-time` is for `at:` and `in:`; a refusal stores nothing.
#[test]
fn on_time_is_refused_on_every_and_on_an_event() {
    let h = harness("");
    let refused = |trigger: &str| {
        h.store
            .add_commitment_on_time(ROLE, trigger, "look", 30, false)
            .unwrap_err()
            .to_string()
    };
    assert_eq!(
        refused("every:1h"),
        "--on-time works with at: or in: only; a repeating reminder waits for the next sweep"
    );
    for event in [
        "ticket:1:closed",
        "post:question",
        "deploy:done",
        "ticket:*:new",
    ] {
        assert_eq!(
            refused(event),
            "--on-time works with at: or in: only; an event reminder waits for the shared \
             sweep, or with it off starts when the event happens",
            "{event}"
        );
    }
    assert!(h.store.commitments(None, &[]).unwrap().is_empty());
    h.store
        .add_commitment_on_time(ROLE, "at:2026-12-01T00:00Z", "look", 30, false)
        .unwrap();
}

fn add_about(h: &Harness, ticket: TicketId, trigger: &str, text: &str) -> Commitment {
    h.store
        .add_commitment_about(ticket, trigger, || {
            h.store.add_commitment(ROLE, trigger, text, 30)
        })
        .unwrap()
}

/// The line that follows `commitment`'s in a brief's subject.
fn facts(brief: &str, commitment: &Commitment) -> String {
    let head = format!("{} ", commitment.name());
    let mut lines = brief.lines().skip_while(|line| !line.starts_with(&head));
    lines.next().unwrap_or_else(|| panic!("{brief}"));
    lines.next().unwrap_or_default().to_string()
}

/// t-1477, D-1468-1: a reminder keeps the adding run's ticket or the one
/// `--ticket` names, and the shared run is told where each stands.
#[test]
fn the_shared_brief_gives_the_stored_and_the_named_tickets_facts() {
    let mut h = harness("");
    let ran_on = ticket(&h.store, "one", &[]).id;
    let named = ticket(&h.store, "two", &[]).id;
    h.store.append_event(named, "unparked", &json!({})).unwrap();
    let merged = add(&h, &format!("ticket:{ran_on}:merged"), "after the merge");
    h.store
        .append_event(ran_on, "merge.done", &json!({"pr": 1, "commit": "c"}))
        .unwrap();
    let [run] = h.tick().try_into().unwrap();
    h.writing(Some(run));
    let stored = add(&h, "in:2m", "stored words");
    let over = add_about(&h, named, "in:2m", "named words");
    done(&h, &merged);
    h.writing(None);
    let neither = add(&h, "in:2m", "bare words");
    // A closed ticket is taken and shown as closed.
    let gone = ticket(&h.store, "three", &[]).id;
    h.store.close_ticket(gone).unwrap();
    let closed = add_about(&h, gone, "in:2m", "closed words");
    assert_eq!(stored.about_ticket, Some(ran_on));
    assert_eq!(over.about_ticket, Some(named));
    assert_eq!(neither.about_ticket, None);

    // The first run settles, so the role is free for the shared one.
    assert!(h.tick().is_empty());
    assert!(later(&h, 4).is_empty());
    let [_] = later(&h, 6).try_into().unwrap();
    let brief = brief(&h);
    let line = facts(&brief, &stored);
    assert!(
        line.starts_with(&format!("Ticket {ran_on}: open, step ")),
        "{line}"
    );
    assert!(line.contains(" merge.done: "), "{line}");
    let line = facts(&brief, &over);
    assert!(
        line.starts_with(&format!("Ticket {named}: open, step ")),
        "{line}"
    );
    assert!(line.contains("; last event E-"), "{line}");
    assert!(line.ends_with(" unparked: {}"), "{line}");
    assert_eq!(facts(&brief, &neither), "");
    let line = facts(&brief, &closed);
    assert!(
        line.starts_with(&format!("Ticket {gone}: closed, step ")),
        "{line}"
    );
}

/// D-1477-1: an `--on-time` run shows the same facts, and a reminder it adds
/// is about the same ticket.
#[test]
fn an_on_time_run_is_given_its_tickets_facts_and_passes_the_ticket_on() {
    let mut h = harness("");
    let named = ticket(&h.store, "one", &[]).id;
    let urgent = h
        .store
        .add_commitment_about(named, "in:2m", || {
            h.store
                .add_commitment_on_time(ROLE, "in:2m", "the deadline", 30, false)
        })
        .unwrap();
    let [own] = later(&h, 4).try_into().unwrap();
    let brief = brief(&h);
    let line = facts(&brief, &urgent);
    assert!(
        line.starts_with(&format!("Ticket {named}: open, step ")),
        "{brief}"
    );

    h.writing(Some(own));
    let next = h
        .store
        .add_repeating_commitment(ROLE, "every:1h", "again", 30, Some(1_000_000))
        .unwrap();
    assert_eq!(next.about_ticket, Some(named));
    // An event reminder keeps nothing of the run.
    let event = add(&h, &format!("ticket:{named}:closed"), "event words");
    assert_eq!(event.about_ticket, None);
}

/// D-1477-1: a closed ticket's step shows in an `--on-time` run too.
#[test]
fn an_on_time_run_is_given_a_closed_tickets_step() {
    let h = harness("");
    let gone = ticket(&h.store, "one", &[]).id;
    h.store
        .append_event(gone, "merge.done", &json!({"pr": 1, "commit": "c"}))
        .unwrap();
    h.store.close_ticket(gone).unwrap();
    let urgent = h
        .store
        .add_commitment_about(gone, "in:2m", || {
            h.store
                .add_commitment_on_time(ROLE, "in:2m", "the deadline", 30, false)
        })
        .unwrap();
    let [_] = later(&h, 4).try_into().unwrap();
    let brief = brief(&h);
    let line = facts(&brief, &urgent);
    assert!(
        line.starts_with(&format!(
            "Ticket {gone}: closed, step after_merge; last event E-"
        )),
        "{brief}"
    );
}

#[test]
fn closing_a_timed_reminders_ticket_neither_fires_nor_closes_it() {
    let h = harness("");
    let named = ticket(&h.store, "one", &[]).id;
    let timed = add_about(&h, named, "in:30m", "still due");
    h.store.close_ticket(named).unwrap();
    h.store.fire_due().unwrap();
    assert!(h.tick().is_empty());
    let after = h.store.commitment(timed.id).unwrap();
    assert_eq!(after.state, CommitmentState::Open);
    assert_eq!((after.fires, after.fired_post), (0, None));
}
