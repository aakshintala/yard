//! Alert causes are checked again at the queued-to-running boundary.

use super::*;
use crate::store::testing::{new_ticket, store};
use crate::store::{Activating, ActivationState, NewPost, ParkRouting};
use serde_json::json;

fn setup() -> Store {
    let (store, _) = store();
    let mut routing = ParkRouting::default();
    routing.activating.insert(
        "surveyor".into(),
        Activating {
            wake_on: vec![],
            max_parallel: 3,
            max_minutes: 30,
            max_tokens_per_day: Some(1_000_000),
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    store.with_routing(routing)
}

fn alert(store: &Store, ticket: TicketId) -> i64 {
    let post = store
        .new_post(&NewPost {
            sender: "yardd".into(),
            addressee: Some("surveyor".into()),
            kind: PostKind::Alert,
            ticket: Some(ticket),
            reply_to: None,
            body: "A record needs attention".into(),
        })
        .unwrap()
        .id;
    let batch = store
        .create_alert_batch("surveyor", 600_000, &[post])
        .unwrap();
    store
        .start_activation(
            "surveyor",
            Subject::of(SubjectKind::Alerts, Some(batch)),
            "yardd",
        )
        .unwrap();
    post
}

fn job(store: &Store, ticket: TicketId, key: &str) -> i64 {
    store
        .conn
        .execute(
            "INSERT INTO runs (ticket_id, host, started_at) VALUES (?1, 'test', 1000)",
            [ticket.0],
        )
        .unwrap();
    let run = store.conn.last_insert_rowid();
    store
        .conn
        .execute(
            "INSERT INTO jobs (run_id, kind, key, started_at) VALUES (?1, 'build', ?2, 1000)",
            params![run, key],
        )
        .unwrap();
    store.conn.last_insert_rowid()
}

#[test]
fn a_resolved_alert_starts_no_queued_activation() {
    let store = setup();
    let ticket = store.new_ticket(&new_ticket("alert", &[])).unwrap().id;
    let post = alert(&store, ticket);
    assert_eq!(store.startable_activations().unwrap().len(), 1);
    store.close_if_open(post, "The cause ended").unwrap();
    assert!(store.startable_activations().unwrap().is_empty());
    assert!(
        store
            .activations(Some("surveyor"), None)
            .unwrap()
            .iter()
            .all(|a| a.state == ActivationState::Ended)
    );
}

#[test]
fn a_newer_job_invalidates_the_failed_job_alert() {
    let store = setup();
    let ticket = store.new_ticket(&new_ticket("job", &[])).unwrap().id;
    let old = job(&store, ticket, "failed");
    let post = alert(&store, ticket);
    store.alert_record(post, "job", old).unwrap();
    assert_eq!(store.startable_activations().unwrap().len(), 1);
    job(&store, ticket, "retry");
    assert!(store.startable_activations().unwrap().is_empty());
    assert!(!store.topic(post).unwrap().open);
}

#[test]
fn a_closed_finding_invalidates_its_alert() {
    let store = setup();
    let ticket = store.new_ticket(&new_ticket("finding", &[])).unwrap().id;
    let job = job(&store, ticket, "review");
    store.conn.execute("INSERT INTO reviews (ticket_id, kind, commit_id, job_id, at) VALUES (?1, 'code', 'abc', ?2, 1000)", params![ticket.0, job]).unwrap();
    let review = store.conn.last_insert_rowid();
    store
        .conn
        .execute(
            "INSERT INTO findings (review_id, body, state) VALUES (?1, 'gap', 'open')",
            [review],
        )
        .unwrap();
    let finding = store.conn.last_insert_rowid();
    let post = alert(&store, ticket);
    store.alert_record(post, "finding", finding).unwrap();
    assert_eq!(store.startable_activations().unwrap().len(), 1);
    store
        .conn
        .execute(
            "UPDATE findings SET state = 'closed' WHERE id = ?1",
            [finding],
        )
        .unwrap();
    assert!(store.startable_activations().unwrap().is_empty());
    assert!(!store.topic(post).unwrap().open);
}

fn park(store: &Store, ticket: TicketId) -> EventRow {
    store
        .append_event(
            ticket,
            "parked",
            &json!({"reason": "job_failed", "step": "build", "seen": "failed", "for": "surveyor"}),
        )
        .unwrap()
}

#[test]
fn a_failed_job_park_persists_the_job_and_resolves_when_a_new_job_starts() {
    let store = setup();
    let ticket = store.new_ticket(&new_ticket("job park", &[])).unwrap().id;
    let old = job(&store, ticket, "old build");
    let row = park(&store, ticket);
    store.old_park_root(ticket).unwrap();
    let post = store.open_park(ticket).unwrap().unwrap();
    let bound: i64 = store
        .conn
        .query_row(
            "SELECT record FROM alert_records WHERE post = ?1 AND kind = 'job'",
            [post.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(bound, old);
    assert!(
        store
            .alert_current(Subject::of(SubjectKind::Park, Some(row.seq)))
            .unwrap()
    );
    job(&store, ticket, "new build");
    assert!(
        !store
            .alert_current(Subject::of(SubjectKind::Park, Some(row.seq)))
            .unwrap()
    );
    assert!(!store.topic(post.id).unwrap().open);
}

#[test]
fn repeated_reports_keep_the_same_open_park_identity() {
    let store = setup();
    let ticket = store.new_ticket(&new_ticket("repeated", &[])).unwrap().id;
    let old = park(&store, ticket);
    store.old_park_root(ticket).unwrap();
    let post = store.open_park(ticket).unwrap().unwrap();
    let new = park(&store, ticket);
    assert_eq!(store.open_park(ticket).unwrap().unwrap().id, post.id);
    let original: i64 = store
        .conn
        .query_row(
            "SELECT record FROM alert_records WHERE post = ?1 AND kind = 'park'",
            [post.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(original, old.seq);
    assert!(
        store
            .alert_current(Subject::of(SubjectKind::Park, Some(old.seq)))
            .unwrap()
    );
    assert!(
        store
            .alert_current(Subject::of(SubjectKind::Park, Some(new.seq)))
            .unwrap()
    );
    assert!(store.topic(post.id).unwrap().open);
}

#[test]
fn plain_posts_do_not_acknowledge_churn_but_notes_do_until_the_next_churn() {
    let store = setup();
    let ticket = store.new_ticket(&new_ticket("churn", &[])).unwrap().id;
    store
        .append_event(ticket, "wait_ci.done", &json!({"commit": "abc"}))
        .unwrap();
    store
        .append_event(ticket, "merge.repair_started", &json!({}))
        .unwrap();
    store
        .new_post(&NewPost {
            sender: "surveyor".into(),
            addressee: Some("all".into()),
            kind: PostKind::Post,
            ticket: Some(ticket),
            reply_to: None,
            body: "This is just a discussion".into(),
        })
        .unwrap();
    assert!(
        !store
            .churn_acknowledged(ticket, &store.events(ticket).unwrap())
            .unwrap()
    );
    store
        .note(ticket, "surveyor", "This churn is expected", None)
        .unwrap();
    assert!(
        store
            .churn_acknowledged(ticket, &store.events(ticket).unwrap())
            .unwrap()
    );
    store
        .append_event(ticket, "merge.repair_started", &json!({}))
        .unwrap();
    assert!(
        !store
            .churn_acknowledged(ticket, &store.events(ticket).unwrap())
            .unwrap()
    );
    store
        .record_decision(
            ticket,
            crate::store::DecisionKind::Role,
            "Expected again",
            None,
            Some("surveyor"),
            None,
        )
        .unwrap();
    assert!(
        store
            .churn_acknowledged(ticket, &store.events(ticket).unwrap())
            .unwrap()
    );
    store
        .append_event(ticket, "wait_ci.done", &json!({"commit": "def"}))
        .unwrap();
    assert!(
        !store
            .churn_acknowledged(ticket, &store.events(ticket).unwrap())
            .unwrap()
    );
}

#[test]
fn owner_decision_acknowledges_churn_until_further_churn() {
    let store = setup();
    let ticket = store
        .new_ticket(&new_ticket("owner ruling", &[]))
        .unwrap()
        .id;
    store
        .append_event(ticket, "wait_ci.done", &json!({"commit": "abc"}))
        .unwrap();
    store
        .append_event(ticket, "merge.repair_started", &json!({}))
        .unwrap();
    store
        .record_decision(
            ticket,
            crate::store::DecisionKind::Owner,
            "Merges are expected",
            None,
            None,
            None,
        )
        .unwrap();
    assert!(
        store
            .churn_acknowledged(ticket, &store.events(ticket).unwrap())
            .unwrap()
    );
    store
        .append_event(ticket, "merge.repair_started", &json!({}))
        .unwrap();
    assert!(
        !store
            .churn_acknowledged(ticket, &store.events(ticket).unwrap())
            .unwrap()
    );
}

#[test]
fn a_legacy_role_note_uses_its_time_without_counting_later_churn() {
    let (store, clock) = store();
    let ticket = store
        .new_ticket(&new_ticket("legacy note", &[]))
        .unwrap()
        .id;
    store
        .append_event(ticket, "wait_ci.done", &json!({"commit": "abc"}))
        .unwrap();
    store
        .append_event(ticket, "merge.repair_started", &json!({}))
        .unwrap();
    clock.advance(std::time::Duration::from_secs(60));
    let note = store
        .note(ticket, "surveyor", "This is expected", None)
        .unwrap();
    // Stores written before this migration have no sequence watermark.
    store
        .conn
        .execute(
            "DELETE FROM ticket_note_sequences WHERE post = ?1",
            [note.id],
        )
        .unwrap();
    assert!(
        store
            .churn_acknowledged(ticket, &store.events(ticket).unwrap())
            .unwrap()
    );
    store
        .append_event(ticket, "merge.repair_started", &json!({}))
        .unwrap();
    assert!(
        !store
            .churn_acknowledged(ticket, &store.events(ticket).unwrap())
            .unwrap()
    );
}

#[test]
fn an_old_park_is_not_current_after_unpark_or_a_replacement() {
    let store = setup();
    let ticket = store.new_ticket(&new_ticket("park", &[])).unwrap().id;
    let row = store
        .append_event(
            ticket,
            "parked",
            &json!({"reason": "job_failed", "step": "build", "seen": "failed", "for": "surveyor"}),
        )
        .unwrap();
    let post = store.open_park(ticket).unwrap().unwrap();
    let bound: i64 = store
        .conn
        .query_row(
            "SELECT record FROM alert_records WHERE post = ?1 AND kind = 'park'",
            [post.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(bound, row.seq);
    assert!(
        store
            .alert_current(Subject::of(SubjectKind::Park, Some(row.seq)))
            .unwrap()
    );
    store.append_event(ticket, "unparked", &json!({})).unwrap();
    assert!(
        !store
            .alert_current(Subject::of(SubjectKind::Park, Some(row.seq)))
            .unwrap()
    );
    store
        .append_event(
            ticket,
            "parked",
            &json!({"reason": "job_failed", "step": "build", "seen": "again", "for": "surveyor"}),
        )
        .unwrap();
    assert!(
        !store
            .alert_current(Subject::of(SubjectKind::Park, Some(row.seq)))
            .unwrap()
    );
}
