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
            brief.contains(&format!("{} when {}", one.name(), one.trigger)),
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
        "--on-time works with at: or in: only; a repeating reminder waits for the next sweep, \
         up to 10 minutes"
    );
    for event in [
        "ticket:1:closed",
        "post:question",
        "deploy:done",
        "ticket:*:new",
    ] {
        assert_eq!(
            refused(event),
            "--on-time works with at: or in: only; an event reminder starts its run when the \
             event happens",
            "{event}"
        );
    }
    assert!(h.store.commitments(None, &[]).unwrap().is_empty());
    h.store
        .add_commitment_on_time(ROLE, "at:2026-12-01T00:00Z", "look", 30, false)
        .unwrap();
}
