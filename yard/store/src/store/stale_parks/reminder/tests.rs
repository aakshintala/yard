//! Reminder behaviour at the store and dispatcher-tick boundary.

use crate::store::testing::{TempDir, routing, store, ticket};
use crate::store::{Hold, NewPost, PostKind, Store};
use crate::values::{
    clock::fake::FakeClock,
    ids::{TicketId, Timestamp},
};
use rusqlite::params;
use serde_json::json;
use std::{sync::Arc, time::Duration};

const HOUR: Duration = Duration::from_secs(3600);
const MINUTE: Duration = Duration::from_secs(60);

fn park(store: &Store) -> TicketId {
    let id = ticket(store, "Repair the build", &[]).id;
    store
        .append_event(
            id,
            "parked",
            &json!({"step":"build", "reason":"ci_failed", "seen":"red", "logs":[]}),
        )
        .unwrap();
    id
}
fn tick(store: &Store) {
    store.alert_stale_parks(4, 30).unwrap();
}
fn reminders(store: &Store) -> Vec<(String, i64)> {
    let mut q = store.conn.prepare("SELECT p.addressee, p.id FROM park_reminders r JOIN posts p ON p.id = r.post ORDER BY p.id").unwrap();
    q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}
fn declare(store: &Store, ticket: TicketId, on: &str) {
    let now = store.now().0;
    store.conn.execute("INSERT INTO activations (role, subject_kind, subject_id, ticket, state, queued_at, started_at, ended_at, end_reason, declared, declared_on, declared_at, started_by) VALUES ('flywheel', 'park', '1', ?1, 'ended', ?2, ?2, ?2, 'waiting', 'waiting', ?3, ?2, 'yardd')", params![ticket.0, now, on]).unwrap();
}

#[test]
fn one_notice_at_two_hours_survives_restart_and_wakes_the_role() {
    let dir = TempDir::new("park_reminder", "restart");
    let path = dir.join("yard.db");
    let clock = Arc::new(FakeClock::new(Timestamp(1000)));
    let open = || {
        let mut config = routing();
        config.activating.insert(
            "flywheel".into(),
            crate::store::Activating {
                wake_on: vec![],
                max_parallel: 3,
                max_tokens_per_day: None,
                improve_every_hours: 0,
                always_max_bytes: 8000,
            },
        );
        Store::open(&path, clock.clone())
            .unwrap()
            .with_routing(config)
    };
    let store = open();
    let id = park(&store);
    clock.advance(HOUR * 2 - MINUTE);
    tick(&store);
    assert!(reminders(&store).is_empty());
    clock.advance(MINUTE);
    tick(&store);
    let sent = reminders(&store);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "flywheel");
    let post = store.post(sent[0].1).unwrap();
    assert_eq!(post.ticket, Some(id));
    assert!(post.body.contains("still stopped"));
    let events = store.events(id).unwrap();
    assert_eq!(events.last().unwrap().name, "notice.sent");
    assert_eq!(
        crate::store::last_record(&events).unwrap().name,
        "parked",
        "the reminder must not hide the park from status, unpark or adopt"
    );
    let queued: i64 = store.conn.query_row("SELECT COUNT(*) FROM activations WHERE role = 'flywheel' AND subject_kind = 'post' AND subject_id = ?1", [post.id.to_string()], |row| row.get(0)).unwrap();
    assert_eq!(queued, 1, "the notice queues a role activation");
    drop(store);
    let store = open();
    tick(&store);
    assert_eq!(reminders(&store), sent);
}

#[test]
fn changes_of_waiting_role_and_moves_get_a_fresh_interval() {
    let (store, clock) = store();
    let id = park(&store);
    clock.advance(HOUR);
    declare(&store, id, "switchyard");
    clock.advance(HOUR);
    tick(&store);
    assert!(reminders(&store).is_empty());
    clock.advance(HOUR);
    tick(&store);
    assert_eq!(reminders(&store)[0].0, "switchyard");
    // A repeated declaration of the same role does not start a new interval.
    clock.advance(MINUTE);
    declare(&store, id, "switchyard");
    clock.advance(HOUR * 2);
    tick(&store);
    assert_eq!(reminders(&store).len(), 1);
    declare(&store, id, "surveyor");
    clock.advance(HOUR * 2);
    tick(&store);
    assert_eq!(reminders(&store)[1].0, "surveyor");
    clock.advance(MINUTE);
    store
        .move_park(id, "surveyor", "flywheel", Some("yours"), || Ok(()))
        .unwrap();
    tick(&store);
    assert_eq!(reminders(&store).len(), 2);
    clock.advance(HOUR * 2);
    tick(&store);
    assert_eq!(reminders(&store)[2].0, "surveyor");
}

#[test]
fn owner_holds_timed_stops_and_ticket_holds_are_not_reminded() {
    for case in [
        "hold",
        "until",
        "owner_taker",
        "owner_wait",
        "owner_post",
        "owner_question",
    ] {
        let (store, clock) = store();
        let id = park(&store);
        match case {
            "hold" => store.hold(id, &Hold::Sighting).unwrap(),
            "until" => {
                let until = store
                    .check_until(id, "flywheel", "host:a:free", &["a".to_string()])
                    .unwrap();
                store.set_until(id, "flywheel", &until).unwrap();
            }
            "owner_taker" => {
                store
                    .move_park(id, "owner", "flywheel", Some("yours"), || Ok(()))
                    .unwrap();
            }
            "owner_wait" => declare(&store, id, "owner"),
            "owner_post" | "owner_question" => {
                store
                    .new_post(&NewPost {
                        sender: "flywheel".into(),
                        addressee: Some("owner".into()),
                        kind: if case == "owner_post" {
                            PostKind::Post
                        } else {
                            PostKind::Question
                        },
                        ticket: Some(id),
                        reply_to: None,
                        body: "Please decide.".into(),
                    })
                    .unwrap();
            }
            _ => unreachable!(),
        }
        clock.advance(HOUR * 3);
        tick(&store);
        assert!(reminders(&store).is_empty(), "{case}");
    }
}
