//! Yard-facing store scenarios. Edit for integration coverage, not SQL invariants.

use crate::store::testing::TicketEvents;
use crate::store::testing::{store, ticket};
use crate::store::{
    Activation, Exit, MESSAGE_DELIVERED, NewPost, Post, PostKind, Started, Store, Subject,
};
use rusqlite::params;
use serde_json::json;
const ROLE: &str = "flywheel";

fn post(store: &Store, sender: &str, to: &str, kind: PostKind, reply_to: Option<i64>) -> Post {
    store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: (!to.is_empty()).then(|| to.to_string()),
            kind,
            ticket: None,
            reply_to,
            body: format!("A {} from {sender}.", kind.word()),
        })
        .unwrap()
}

/// A routing under which `ROLE` has activations on.
fn activating() -> crate::store::ParkRouting {
    let mut routing = crate::store::testing::team();
    routing.activating.insert(
        ROLE.to_string(),
        crate::store::Activating {
            wake_on: Vec::new(),
            max_parallel: 3,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    routing
}

/// A running activation of `ROLE` on `subject`.
fn running(store: &Store, subject: &str) -> Activation {
    let written = subject;
    let subject = Subject::parse(subject).unwrap();
    // The post that opened the subject may have queued it already.
    let id = match store.start_activation(ROLE, subject, "owner") {
        Ok(row) => row.id,
        Err(_) => {
            let queued = store.startable_activations().unwrap();
            queued.iter().find(|row| row.subject == written).unwrap().id
        }
    };
    let row = store.activation(id).unwrap();
    let started = Started {
        key: row.job_key(),
        ..Started::default()
    };
    store.mark_running(id, &started).unwrap()
}

/// The post id in an item `P-<id>`.
fn post_id(item: &str) -> Option<i64> {
    item.strip_prefix("P-")?.parse().ok()
}

/// An activation that ends while a send is with the supervisor leaves it
/// pending for the answer: `sent` is a delivery then, appended as
/// `message.delivered` to the ticket's record, and starts no second
/// activation; one with no send in flight is answered `ended` as before.
#[test]
fn an_activation_ending_with_a_send_in_flight_keeps_its_answer() {
    for remote in [false, true] {
        let (store, clock) = store();
        let store = store.with_routing(activating());
        let t = ticket(&store, "one", &[]).id;
        let root = post(&store, "surveyor", ROLE, PostKind::Post, None);
        let activation = running(&store, &format!("topic:{}", root.id));
        crate::store::testing::connection(&store)
            .execute(
                "UPDATE activations SET ticket = ?2 WHERE id = ?1",
                params![activation.id, t.0],
            )
            .unwrap();
        clock.advance(std::time::Duration::from_secs(1));
        post(&store, "surveyor", "", PostKind::Post, Some(root.id));
        let [send] = store
            .sends_for(&activation.job_key())
            .unwrap()
            .try_into()
            .unwrap();
        if remote {
            // Remote placement remains gated. Seed only its immutable route,
            // as the later activation wiring will record before sending.
            crate::store::testing::connection(&store).execute(
                "INSERT INTO role_routes (activation, key, host, generation, account, runner, mapping_revision)
                 VALUES (?1, ?2, 'remote', 1, 'role-account', 'role.sock', 'mapping-1')",
                params![activation.id, activation.job_key()],
            ).unwrap();
        }
        store.mark_sending(send.id, true).unwrap();
        store
            .end_activation(
                activation.id,
                Exit::Job { succeeded: true },
                &Default::default(),
            )
            .unwrap();
        assert_eq!(
            store.sends_for(&activation.job_key()).unwrap()[0].state,
            "pending"
        );
        if remote {
            crate::sends::deliver_job(&store, &activation.job_key(), &|_, _, _| {
                Err(crate::ports::PortError::HostDown {
                    host: "remote".into(),
                })
            })
            .unwrap();
            store.end_stale_sends(&|_| false).unwrap();
            assert_eq!(
                store.sends_for(&activation.job_key()).unwrap()[0].state,
                "pending"
            );
            crate::sends::deliver_job(&store, &activation.job_key(), &|_, _, _| {
                Ok(harness::Sent::Sent)
            })
            .unwrap();
        } else {
            store.answer_send(send.id, harness::Sent::Sent).unwrap();
        }
        assert_eq!(
            store.sends_for(&activation.job_key()).unwrap()[0].state,
            "sent"
        );
        assert_eq!(
            store.delivered_to_activation(activation.id).unwrap(),
            [format!("P-{}", send.item.trim_start_matches("P-"))]
        );
        // The delivery is in the record.
        let delivered: Vec<_> = store
            .events(t)
            .unwrap()
            .into_iter()
            .filter(|row| row.name == MESSAGE_DELIVERED)
            .collect();
        assert_eq!(delivered.len(), 1);
        assert_eq!(
            delivered[0].payload,
            json!({"job": activation.job_key(), "how": "mid_run",
                   "activation": activation.id, "post": post_id(&send.item)})
        );
    }
}
