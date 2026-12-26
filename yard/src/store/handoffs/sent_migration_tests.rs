//! The migration that records what a verify was sent (t-1529), on a verify
//! that was in flight when it ran.

use std::time::Duration;

use serde_json::{Value, json};

use crate::ports::job_runner::JobKind;
use crate::store::reviewer_forms::verify_verdict;
use crate::store::testing::{store, ticket};
use crate::store::{Cause, Held, Job, ReviewKind, Store};
use crate::types::{CommitSha, FindingId, TicketId};

const TICK: Duration = Duration::from_secs(1);

/// Take the store back to before the column, then run the migration.
fn migrate(store: &Store) {
    let (_, sql) = crate::store::MIGRATIONS
        .iter()
        .find(|(name, _)| name.ends_with("_job_sent_findings"))
        .unwrap();
    store
        .conn
        .execute_batch(&format!(
            "BEGIN; ALTER TABLE jobs DROP COLUMN sent_findings; {sql} COMMIT;"
        ))
        .unwrap();
}

/// A ticket whose review raised three findings, the first settled before its
/// verify starts: the ticket, the running verify and the two it was sent.
fn in_flight(store: &Store, tick: impl Fn()) -> (TicketId, Job, [FindingId; 2]) {
    let id = ticket(store, "work", &[]).id;
    let run = store.start_run(id, "test-host").unwrap();
    let review = store.new_job(run, id, JobKind::Review).unwrap().id;
    let held = Held {
        ticket: id,
        holder: "lane-a",
        lease: Duration::from_secs(60),
    };
    store.claim(id, held.holder, held.lease).unwrap();
    let bodies = ["a", "b", "c"].map(|body| (body.to_string(), Cause::Implementation));
    let commit = CommitSha("c1".to_string());
    let (_, found) = store
        .record_review(
            held,
            ReviewKind::Code,
            &commit,
            review,
            &bodies,
            |_, ids| Ok(("review.done".to_string(), json!({"findings": ids}))),
        )
        .unwrap();
    settle(store, id, &found[..1]);
    tick();
    let verify = store.new_job(run, id, JobKind::Verify).unwrap();
    tick();
    (id, verify, [found[1], found[2]])
}

fn settle(store: &Store, ticket: TicketId, findings: &[FindingId]) {
    let payload = json!({"findings": findings, "by": "surveyor"});
    store
        .settle_findings(ticket, findings, "findings.settled", &payload)
        .unwrap();
}

fn closing(findings: &[FindingId]) -> Value {
    let closed: serde_json::Map<String, Value> = findings
        .iter()
        .map(|id| (id.0.to_string(), json!("closed")))
        .collect();
    json!({ "findings": closed })
}

#[test]
fn a_retried_verify_keeps_its_original_sent_findings_after_settlement() {
    let (store, clock) = store();
    let (id, verify, sent) = in_flight(&store, || clock.advance(TICK));
    store.set_job_sent(verify.id, &sent).unwrap();
    settle(&store, id, &sent[..1]);
    // A start failed after writing its order; the next attempt sees only the
    // finding still open, but the runner takes the original order from disk.
    store.set_job_sent(verify.id, &sent[1..]).unwrap();
    assert_eq!(store.job_sent(verify.id).unwrap(), Some(sent.to_vec()));
    store
        .end_job_with_form(
            id,
            Some(&verify.key),
            &verify.key,
            "approved",
            &closing(&sent).to_string(),
        )
        .expect("the original verify form remains valid");
}

/// Findings settled before the migration, after it, or both: the running
/// verify ends with the form that names what it was sent.
#[test]
fn a_verify_running_at_the_migration_keeps_the_findings_it_was_sent() {
    for (before, after) in [(2, 0), (1, 0), (1, 1), (0, 2)] {
        let (store, clock) = store();
        let (id, verify, sent) = in_flight(&store, || clock.advance(TICK));
        settle_some(&store, id, &sent[..before]);
        migrate(&store);
        assert_eq!(store.job_sent(verify.id).unwrap(), Some(sent.to_vec()));
        settle_some(&store, id, &sent[before..before + after]);
        let form = closing(&sent).to_string();
        store
            .end_job_with_form(id, Some(&verify.key), &verify.key, "approved", &form)
            .unwrap_or_else(|error| panic!("{before} before, {after} after: {error:?}"));
    }
}

fn settle_some(store: &Store, ticket: TicketId, findings: &[FindingId]) {
    if !findings.is_empty() {
        settle(store, ticket, findings);
    }
}

/// A form the old check took, against what was open then, still reads after
/// the migration: the conductor had not read it yet.
#[test]
fn a_form_recorded_before_the_migration_still_reads_after_it() {
    for before in [0, 1, 2] {
        let (store, clock) = store();
        let (id, verify, sent) = in_flight(&store, || clock.advance(TICK));
        settle_some(&store, id, &sent[..before]);
        clock.advance(TICK);
        let named = &sent[before..];
        let form = closing(named);
        store
            .end_job_with_form(
                id,
                Some(&verify.key),
                &verify.key,
                "approved",
                &form.to_string(),
            )
            .unwrap();
        clock.advance(TICK);
        settle_some(&store, id, named);
        migrate(&store);
        let read = store.job_sent(verify.id).unwrap().unwrap();
        assert_eq!(read, named);
        let handoff = store.handoff(verify.id).unwrap().unwrap();
        assert!(verify_verdict(&handoff.form, &read).is_ok());
    }
}

/// A verify whose verdict is recorded is left alone.
#[test]
fn a_verify_already_read_is_not_filled_in() {
    let (store, clock) = store();
    let (id, verify, _) = in_flight(&store, || clock.advance(TICK));
    let payload = json!({"job": verify.id, "commit": "c1", "open": []});
    store.append_event(id, "verify.done", &payload).unwrap();
    migrate(&store);
    assert_eq!(store.job_sent(verify.id).unwrap(), None);
}
