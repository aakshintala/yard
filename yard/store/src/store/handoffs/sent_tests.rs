//! What a verify was sent stays as first recorded (t-1529).

use crate::store::testing::StoreTestEnd;

use std::time::Duration;

use serde_json::{Value, json};

use crate::store::testing::{store, ticket};
use crate::store::{Cause, Held, Job, ReviewKind, Store};
use crate::values::ids::{CommitSha, FindingId, TicketId};
use crate::values::runner::JobKind;

const TICK: Duration = Duration::from_secs(1);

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
