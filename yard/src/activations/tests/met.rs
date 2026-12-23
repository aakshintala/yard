//! Commitments a ticket's close left met (roles.md section 2a).

use super::*;
use crate::ports::job_runner::{JobKind, JobState};

/// The `met` line of `commitment` in the brief of the last job started.
fn listed(h: &Harness, commitment: &crate::store::Commitment) -> usize {
    let line = format!("- {} (met, closed by yardd) ", commitment.name());
    h.jobs
        .started()
        .last()
        .unwrap()
        .brief
        .matches(&line)
        .count()
}

/// Merge and close `ticket`.
fn merge_and_close(h: &Harness, ticket: TicketId) {
    h.store
        .append_event(ticket, "merge.done", &json!({"pr": 1, "commit": "c"}))
        .unwrap();
    h.store.close_ticket(ticket).unwrap();
}

/// t-1475, D-1475-1: a met reminder starts no run, and its line stays in
/// the role's briefs until a run that carried it ends cleanly.
#[test]
fn a_met_reminder_starts_no_run_and_is_listed_until_a_run_ends_cleanly() {
    let mut h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let met = h
        .store
        .add_commitment(ROLE, &format!("ticket:{t1}:parked"), "look again", 30)
        .unwrap();
    merge_and_close(&h, t1);
    assert!(h.tick().is_empty());
    assert!(h.rows().is_empty());

    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    let note = h.post("owner", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    assert_eq!(listed(&h, &met), 1);

    let [retry] = h.tick().try_into().unwrap();
    h.jobs.hold(true);
    assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
    assert_eq!(listed(&h, &met), 1);
    h.writing(Some(retry));
    h.post(ROLE, "", PostKind::Post, Some(note));
    h.writing(None);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(retry).end_reason, Some(EndReason::Settled));

    h.post("owner", ROLE, PostKind::Post, None);
    let [_] = h.tick().try_into().unwrap();
    assert_eq!(listed(&h, &met), 0);
}

#[test]
fn a_resumed_session_is_told_of_a_met_reminder() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let other = ticket(&h.store, "two", &[]).id;
    h.settled_park(t1);
    let met = h
        .store
        .add_commitment(ROLE, &format!("ticket:{other}:parked"), "look again", 30)
        .unwrap();
    merge_and_close(&h, other);
    let prompt = h.resumed_park(t1);
    assert!(
        section(&prompt, "Commitments met").contains(&met.name()),
        "{prompt}"
    );
}

#[test]
fn a_reminder_added_even_if_closed_still_starts_a_run() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.store
        .add_commitment_even_if_closed(ROLE, &format!("ticket:{t1}:parked"), "look", 30)
        .unwrap();
    merge_and_close(&h, t1);
    let [_] = h.tick().try_into().unwrap();
}
