//! Commitments and role wakes across dispatcher stops. Edit for these scenarios.
use crate::store::testing::TicketEvents;
use crate::store::testing::{store, ticket};
use crate::store::{CommitmentState, Post, PostFilter, PostKind, Store};
use crate::types::TicketId;
use crate::values::step::ParkReason;
use serde_json::json;
const CAP: u32 = 30;

fn due(store: &Store, role: &str) -> Vec<Post> {
    store
        .read_posts(&PostFilter {
            addressee: role,
            after: 0,
            kind: Some(PostKind::Due),
            open_questions: false,
        })
        .unwrap()
}

/// A store where `surveyor` takes a stopped park, and it and `flywheel`
/// are both woken by any park.
fn stops() -> Store {
    use crate::store::Activating;

    let mut routing = crate::store::testing::team();
    routing
        .parks
        .insert("stopped".to_string(), "surveyor".to_string());
    for role in ["surveyor", "flywheel"] {
        routing.roles.push(role.to_string());
        routing.activating.insert(
            role.to_string(),
            Activating {
                wake_on: vec!["ticket:*:parked".to_string()],
                max_parallel: 4,
                max_tokens_per_day: None,
                improve_every_hours: 0,
                always_max_bytes: 8000,
            },
        );
    }
    store().0.with_routing(routing)
}

/// Park `id` as stopped, by `by`'s stop of its job when given.
fn stop(store: &Store, id: TicketId, by: Option<&str>) {
    if let Some(by) = by {
        store
            .append_event(id, "job.stopped", &json!({"job": 1, "by": by}))
            .unwrap();
    }
    crate::dispatcher::park_here(store, id, ParkReason::Stopped, "stopped".to_string()).unwrap();
}

/// The kinds of run `role` has queued on `id`, sorted.
fn runs(store: &Store, role: &str, id: TicketId) -> Vec<String> {
    let mut kinds: Vec<String> = store
        .activations(Some(role), None)
        .unwrap()
        .into_iter()
        .filter(|run| run.ticket == Some(id))
        .map(|run| run.subject.split(':').next().unwrap().to_string())
        .collect();
    kinds.sort();
    kinds
}

#[test]
fn a_roles_own_stop_starts_no_run_of_it_and_another_stop_does() {
    for by in [Some("surveyor"), Some("flywheel"), Some("owner"), None] {
        let store = stops();
        let id = ticket(&store, "one", &[]).id;
        stop(&store, id, by);
        // Recorded and addressed to its taker, whoever stopped it.
        let event = store.events(id).unwrap().pop().unwrap();
        assert_eq!(event.name, "parked");
        assert_eq!(event.payload["for"], "surveyor");
        assert_eq!(event.payload["stopped_by"].as_str(), by);
        for role in ["surveyor", "flywheel"] {
            let expected: &[&str] = match role {
                _ if by == Some(role) => &[],
                "surveyor" => &["due", "park"],
                _ => &["due"],
            };
            assert_eq!(
                runs(&store, role, id),
                expected,
                "{role}, stopped by {by:?}"
            );
        }
    }
}

/// The conductor parks the interrupted job again after the park was moved
/// back to the role that stopped it: that repeat is not its own stop.
#[test]
fn a_park_repeated_after_a_move_is_not_the_stoppers_own_stop() {
    let store = stops();
    let id = ticket(&store, "one", &[]).id;
    stop(&store, id, Some("surveyor"));
    // A repeat before any move still is.
    stop(&store, id, None);
    assert!(runs(&store, "surveyor", id).is_empty());
    for to in ["flywheel", "surveyor"] {
        store
            .move_park(id, to, "flywheel", Some("yours"), || Ok(()))
            .unwrap();
    }
    let trigger = format!("ticket:{id}:parked:stopped");
    let own = store
        .add_commitment("surveyor", &trigger, "look", CAP)
        .unwrap()
        .id;

    stop(&store, id, None);

    let event = store.events(id).unwrap().pop().unwrap();
    assert_eq!(event.payload["for"], "surveyor");
    assert!(event.payload["stopped_by"].is_null());
    assert!(runs(&store, "surveyor", id).contains(&"due".to_string()));
    let fired = store
        .commitments(Some("surveyor"), &[CommitmentState::Fired])
        .unwrap();
    assert_eq!(fired.iter().map(|c| c.id).collect::<Vec<_>>(), [own]);
}

#[test]
fn a_roles_own_stop_meets_its_commitments_and_fires_another_roles() {
    let store = stops();
    let id = ticket(&store, "one", &[]).id;
    let one_shot =
        |role: &str, trigger: &str| store.add_commitment(role, trigger, "look", CAP).unwrap().id;
    let own = [
        one_shot("surveyor", &format!("ticket:{id}:parked:stopped")),
        one_shot("surveyor", "post:park"),
    ];
    let repeating = ["ticket:*:parked", "post:park"].map(|trigger| {
        store
            .add_repeating_commitment("surveyor", trigger, "look", CAP, Some(1000))
            .unwrap()
            .id
    });
    let other = one_shot("flywheel", &format!("ticket:{id}:parked"));

    stop(&store, id, Some("surveyor"));

    let held = |role: &str, id: i64| {
        store
            .commitments(
                Some(role),
                &[
                    CommitmentState::Open,
                    CommitmentState::Done,
                    CommitmentState::Fired,
                ],
            )
            .unwrap()
            .into_iter()
            .find(|commitment| commitment.id == id)
            .unwrap()
    };
    for id in own {
        let met = held("surveyor", id);
        assert_eq!(met.state, CommitmentState::Done, "{}", met.trigger);
        assert_eq!(met.closed_text.as_deref(), Some("met by your own stop"));
        assert_eq!(met.fired_post, None);
    }
    for id in repeating {
        let kept = held("surveyor", id);
        assert_eq!(kept.state, CommitmentState::Open, "{}", kept.trigger);
        assert_eq!(kept.fires, 0, "{}", kept.trigger);
    }
    assert!(due(&store, "surveyor").is_empty());
    assert!(runs(&store, "surveyor", id).is_empty());
    assert_eq!(held("flywheel", other).state, CommitmentState::Fired);
    assert_eq!(due(&store, "flywheel").len(), 1);
}
