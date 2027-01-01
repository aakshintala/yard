//! Merge holds across dispatcher parks and splits. Edit for these scenarios.
use crate::store::testing::TicketEvents;
use crate::store::testing::{connection, store, ticket};
use crate::store::{Store, TICKET_MERGE_HOLD};
use crate::types::TicketId;
use rusqlite::params;
fn split_held_parent(store: &Store, parent: TicketId) -> Vec<TicketId> {
    crate::dispatcher::park_here(
        store,
        parent,
        crate::conductor::ParkReason::TooBig,
        "split needed".to_string(),
    )
    .unwrap();
    store
        .split_by_hand(
            parent,
            "admin",
            &serde_json::json!([
                {"title": "first", "body": "first slice", "leaves": "main green"},
                {"title": "second", "body": "second slice", "leaves": "main green"}
            ]),
        )
        .unwrap()
}

fn hold_post(store: &Store, parent: TicketId, kind: crate::store::PostKind) -> i64 {
    store
        .new_post(&crate::store::NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("owner".to_string()),
            kind,
            ticket: Some(parent),
            reply_to: None,
            body: "migration ready?".to_string(),
        })
        .unwrap()
        .id
}

#[test]
fn split_holds_observe_events_and_posts_between_setting_and_splitting() {
    use crate::store::PostKind;

    for post in [false, true] {
        let (store, _) = store();
        let parent = ticket(&store, "parent", &[]).id;
        let other = ticket(&store, "watched", &[]).id;
        let trigger = if post {
            format!("post:post:{other}")
        } else {
            format!("ticket:{other}:parked")
        };
        store
            .set_merge_hold_until(parent, "owner", Some("migration pending"), &trigger, &[])
            .unwrap();
        // The clock does not advance: the copied sequence/post baselines,
        // not a timestamp or an event after the split, must catch this.
        if post {
            hold_post(&store, other, PostKind::Post);
        } else {
            crate::dispatcher::park_here(
                &store,
                other,
                crate::conductor::ParkReason::TooBig,
                "watched event".to_string(),
            )
            .unwrap();
        }
        let slices = split_held_parent(&store, parent);
        assert!(store.merge_hold(parent).unwrap().is_some());
        store.settle_merge_holds(&[]).unwrap();
        assert!(store.merge_hold(parent).unwrap().is_none());
        for slice in slices {
            assert!(store.merge_hold(slice).unwrap().is_none(), "{trigger}");
        }
    }
}

#[test]
fn split_holds_copy_the_complete_trigger_observation_state() {
    for (met, never) in [(None, None), (Some(123_i64), None), (None, Some(456_i64))] {
        let (store, _) = store();
        let parent = ticket(&store, "parent", &[]).id;
        let other = ticket(&store, "watched", &[]).id;
        store
            .set_merge_hold_until(
                parent,
                "admin",
                Some("migration pending"),
                &format!("ticket:{other}:closed"),
                &[],
            )
            .unwrap();
        // Include already recorded met/never states, which are persisted
        // independently of the trigger's event and post observation window.
        connection(&store).execute(
            "UPDATE merge_holds SET until_met_at = ?2, until_never_at = ?3 WHERE ticket_id = ?1",
            params![parent.0, met, never],
        ).unwrap();
        let snapshot = |id: TicketId| {
            connection(&store).query_row(
                "SELECT since, until_seq, until_post, until_met_at, until_never_at FROM merge_holds WHERE ticket_id = ?1",
                [id.0],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?, row.get::<_, Option<i64>>(3)?, row.get::<_, Option<i64>>(4)?)),
            ).unwrap()
        };
        let expected = snapshot(parent);
        for slice in split_held_parent(&store, parent) {
            assert_eq!(snapshot(slice), expected);
        }
    }
}

#[test]
fn split_holds_drop_triggers_about_parent_jobs_and_posts() {
    use crate::ports::job_runner::JobKind;
    use crate::store::PostKind;

    for form in ["job", "topic", "question", "alert", "post"] {
        let (store, _) = store();
        let parent = ticket(&store, "parent", &[]).id;
        let trigger = match form {
            "job" => {
                let run = store.start_run(parent, "test-host").unwrap();
                let job = store.new_job(run, parent, JobKind::Build).unwrap().id;
                format!("job:{job}:ended")
            }
            "topic" => format!("topic:{}:closed", hold_post(&store, parent, PostKind::Post)),
            "question" => format!(
                "question:{}:answered",
                hold_post(&store, parent, PostKind::Question)
            ),
            "alert" => format!(
                "alert:{}:resolved",
                hold_post(&store, parent, PostKind::Alert)
            ),
            "post" => format!("post:post:{parent}"),
            _ => unreachable!(),
        };
        store
            .set_merge_hold_until(parent, "admin", Some("migration pending"), &trigger, &[])
            .unwrap();
        let slices = split_held_parent(&store, parent);
        store.close_ticket(parent).unwrap();
        store.settle_merge_holds(&[]).unwrap();
        for slice in slices {
            let hold = store.merge_hold(slice).unwrap().unwrap();
            assert_eq!(
                (hold.by.as_str(), hold.why.as_str()),
                ("admin", "migration pending")
            );
            assert_eq!(store.merge_hold_until(slice).unwrap(), None, "{trigger}");
            let event = store
                .events(slice)
                .unwrap()
                .into_iter()
                .find(|event| event.name == TICKET_MERGE_HOLD)
                .unwrap();
            assert!(event.payload.get("until").is_none(), "{trigger}");
        }
    }
}
