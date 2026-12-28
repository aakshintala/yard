//! Tests of repeating commitments and stops. Edit for those behaviors.

use super::*;

fn repeat(store: &Store, role: &str, trigger: &str) -> Result<Commitment, StoreError> {
    store.add_repeating_commitment(role, trigger, "look", CAP, BUDGET)
}

#[test]
fn a_repeating_trigger_is_a_star_ticket_a_post_kind_or_every_hour_or_more() {
    let (store, _) = store();
    for trigger in [
        "ticket:*:new",
        "ticket:*:closed",
        "ticket:*:merged",
        "ticket:*:parked",
        "ticket:*:parked:questions",
        "post:post",
        "every:1h",
        "every:2d",
    ] {
        let added = repeat(&store, "surveyor", trigger).unwrap();
        assert!(added.repeat, "{trigger}");
        assert_eq!((added.ticket, added.fires), (None, 0), "{trigger}");
    }
    let id = ticket(&store, "one", &[]).id;
    for (trigger, says) in [
        (format!("ticket:{id}:merged"), REPEAT_FORMS),
        (format!("post:post:{id}"), REPEAT_FORMS),
        ("topic:1:closed".to_string(), REPEAT_FORMS),
        ("at:2099-01-01T00:00Z".to_string(), REPEAT_FORMS),
        ("in:2h".to_string(), REPEAT_FORMS),
        ("every:".to_string(), REPEAT_FORMS),
        ("every:h".to_string(), REPEAT_FORMS),
        ("every:1s".to_string(), REPEAT_FORMS),
        ("every:59m".to_string(), "at least 1 hour"),
        ("every:120m".to_string(), "at least 1 hour"),
        ("every:0h".to_string(), "at least 1 hour"),
        ("every:0d".to_string(), "at least 1 hour"),
    ] {
        let error = repeat(&store, "flywheel", &trigger).unwrap_err();
        assert!(error.to_string().contains(says), "{trigger}: {error}");
    }
    // Without --repeat a repeating form is refused, and says so.
    for trigger in ["every:1h", "ticket:*:new", "ticket:*:parked"] {
        let error = store
            .add_commitment("flywheel", trigger, "x", CAP)
            .unwrap_err();
        assert!(error.to_string().contains("--repeat"), "{trigger}: {error}");
    }
    assert_eq!(count(&store), 8);
}

#[test]
fn a_role_with_no_budget_is_refused_naming_the_limit() {
    let (store, _) = store();
    let error = store
        .add_repeating_commitment("surveyor", "every:1h", "x", CAP, None)
        .unwrap_err();
    assert!(
        error.to_string().contains("no max_tokens_per_day"),
        "{error}"
    );
    assert_eq!(count(&store), 0);
}

#[test]
fn the_eleventh_repeating_commitment_is_refused_naming_the_ten() {
    let (store, _) = store();
    for _ in 0..REPEAT_MAX {
        repeat(&store, "surveyor", "post:post").unwrap();
    }
    // One-shot ones and another role's do not count toward the ten.
    store
        .add_commitment("surveyor", "post:alert", "x", CAP)
        .unwrap();
    repeat(&store, "flywheel", "post:post").unwrap();
    let error = repeat(&store, "surveyor", "post:post").unwrap_err();
    let text = error.to_string();
    assert!(text.contains("the most a role may hold (10)"), "{text}");
    assert!(
        text.contains("C-1, C-2") && text.contains("C-10;"),
        "{text}"
    );
    assert!(!text.contains("C-11"), "{text}");
    // Dropping one makes room.
    store
        .close_commitment(3, CommitmentState::Dropped, Some("noise"))
        .unwrap();
    repeat(&store, "surveyor", "post:post").unwrap();
}

#[test]
fn a_repeating_commitment_fires_on_every_match_and_stays_open_until_dropped() {
    let (store, _) = store();
    let parks = repeat(&store, "surveyor", "ticket:*:parked:ci_failed").unwrap();
    let news = repeat(&store, "surveyor", "ticket:*:new").unwrap();
    let notes = repeat(&store, "surveyor", "post:post").unwrap();
    let one = ticket(&store, "one", &[]).id;
    let two = ticket(&store, "two", &[]).id;
    store
        .append_event(one, "parked", &parked("ci_failed"))
        .unwrap();
    store
        .append_event(two, "parked", &parked("job_failed"))
        .unwrap();
    store
        .append_event(two, "parked", &parked("ci_failed"))
        .unwrap();
    note(&store, "owner", "surveyor", Some(one));
    note(&store, "owner", "all", None);
    // Its own post to all matches too.
    note(&store, "surveyor", "all", None);

    let posts = due(&store, "surveyor");
    let bodies: Vec<&str> = posts.iter().map(|post| post.body.as_str()).collect();
    assert_eq!(posts.len(), 7, "{bodies:#?}");
    assert_eq!(
        below(&posts[0]),
        format!(
            "C-{}: look\ntrigger: ticket:*:new\nnew ticket: {one}",
            news.id
        )
    );
    assert_eq!(posts[2].ticket, Some(one));
    assert!(posts[2].body.ends_with(&format!("event: parked on {one}")));
    assert_eq!(posts[3].ticket, Some(two));
    for (c, fires) in [(&parks, 2), (&news, 2), (&notes, 3)] {
        let now = store.commitment(c.id).unwrap();
        assert_eq!((now.state, now.fires), (CommitmentState::Open, fires));
    }
    assert_eq!(
        store.commitment(notes.id).unwrap().fired_post,
        Some(posts[6].id)
    );

    // Done is refused and says to drop it; drop ends it.
    let error = store
        .close_commitment(parks.id, CommitmentState::Done, None)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains(&format!("yard commitment drop C-{} --why", parks.id)),
        "{error}"
    );
    store
        .close_commitment(parks.id, CommitmentState::Dropped, Some("enough"))
        .unwrap();
    store
        .append_event(one, "parked", &parked("ci_failed"))
        .unwrap();
    assert_eq!(due(&store, "surveyor").len(), 7);
}

#[test]
fn every_fires_on_each_period_from_add_time_and_once_after_a_gap() {
    let (store, clock) = store();
    let hourly = repeat(&store, "surveyor", "every:1h").unwrap();
    assert_eq!(hourly.fire_at, Some(Timestamp(1_000 + 3_600_000)));
    for hour in 1..=3 {
        clock.advance(Duration::from_secs(3_599));
        assert!(store.fire_due().unwrap().is_empty(), "hour {hour}");
        clock.advance(Duration::from_secs(1));
        assert_eq!(store.fire_due().unwrap().len(), 1, "hour {hour}");
        assert!(store.fire_due().unwrap().is_empty(), "hour {hour}");
    }
    // Five periods pass unseen: one fire, and the next on the grid.
    clock.advance(Duration::from_secs(5 * 3_600 + 60));
    assert_eq!(store.fire_due().unwrap().len(), 1);
    assert!(store.fire_due().unwrap().is_empty());
    let now = store.commitment(hourly.id).unwrap();
    assert_eq!(now.fires, 4);
    assert_eq!(now.state, CommitmentState::Open);
    assert_eq!(now.fire_at, Some(Timestamp(1_000 + 9 * 3_600_000)));
}

#[test]
fn commitment_tokens_sum_the_activations_its_fires_started() {
    let (store, _) = store();
    let added = repeat(&store, "surveyor", "post:post").unwrap();
    let insert = |role: &str, subject: &str, usage: [Option<i64>; 4]| {
        store
            .conn
            .execute(
                "INSERT INTO activations (role, subject_kind, subject_id, state, end_reason,
                     queued_at, tokens_in, cache_read, cache_write, tokens_out)
                 VALUES (?1, 'due', ?2, 'ended', 'settled', 0, ?3, ?4, ?5, ?6)",
                rusqlite::params![role, subject, usage[0], usage[1], usage[2], usage[3]],
            )
            .unwrap();
    };
    let id = added.id.to_string();
    insert("surveyor", &id, [Some(1), Some(10), Some(100), Some(1000)]);
    insert("surveyor", &id, [Some(2), None, None, None]);
    insert("surveyor", "P-1", [Some(5), None, None, None]);
    insert("flywheel", &id, [Some(7), None, None, None]);
    assert_eq!(store.commitment_tokens(&added).unwrap(), 1113);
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
                max_minutes: 60,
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
