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
