//! Tests of commitment trigger parsing and firing on ticket events.
//! Edit these when ticket event trigger behavior changes.

use super::*;

#[test]
fn triggers_parse_to_their_stored_form_and_any_other_form_is_refused() {
    let t4 = TicketId(4);
    for (written, parsed) in [
        ("ticket:t-4:closed", Trigger::Closed(t4)),
        ("ticket:4:merged", Trigger::Merged(t4)),
        ("ticket:t-4:parked", Trigger::Parked(t4, None)),
        (
            "ticket:4:parked:ci_failed",
            Trigger::Parked(t4, Some(ParkReason::CiFailed)),
        ),
    ] {
        assert_eq!(Trigger::parse(written).unwrap(), parsed);
    }
    for bad in [
        "",
        "ticket",
        "ticket:t-4",
        "ticket:x:closed",
        "ticket:t-0:closed",
        "ticket:t-4:opened",
        "ticket:t-4:closed:x",
        "ticket:t-4:parked:nonsense",
        "ticket:t-4:parked:ci_failed:x",
        "ticket:*:new",
        "post",
        "post:nonsense",
        "post:post:x",
        "post:post:t-4:x",
        // The older kinds are `post` now, and no post is `closed`.
        "post:note",
        "post:reply:t-4",
        "post:closed:4",
        "topic:x:closed",
        "topic:0:closed",
        "topic:5",
        "topic:5:open",
        "topic:5:closed:x",
        "at:2026-12-02T10:00",
        "at:2026-12-02 10:00Z",
        "at:2026-02-29T10:00Z",
        "at:2026-04-31T10:00Z",
        "at:2026-13-01T10:00Z",
        "at:2026-12-02T24:00Z",
        "at:2026-12-02T10:60Z",
        "at:+026-12-02T10:00Z",
        "in:5m",
    ] {
        let error = Trigger::parse(bad).unwrap_err();
        assert!(matches!(&error, StoreError::BadTrigger(_)), "{bad}");
        assert!(error.to_string().contains(TRIGGER_FORMS), "{bad}: {error}");
    }
}

/// Each trigger, with the events that must fire it and some that must
/// not, on its own ticket and on another.
#[test]
fn each_trigger_fires_once_on_its_event_and_not_on_others() {
    // Every event a trigger names, and two no trigger names.
    let events = [
        ("after_merge.done", json!({"unblocked": []})),
        ("merge.done", json!({"pr": 1, "commit": "c"})),
        ("parked", parked("job_failed")),
        ("parked", parked("ci_failed")),
        ("build.done", json!({})),
        ("after_merge.noted", json!({})),
    ];
    // Each trigger, the event that fires it, and the events that do.
    let cases: [(&str, usize, &[usize]); 4] = [
        ("closed", 0, &[0]),
        ("merged", 1, &[1]),
        ("parked", 2, &[2, 3]),
        ("parked:ci_failed", 3, &[3]),
    ];
    for (suffix, firing, fire) in cases {
        let (name, payload) = events[firing].clone();
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let other = ticket(&store, "two", &[]).id;
        let added = store
            .add_commitment("surveyor", &format!("ticket:{id}:{suffix}"), "look", CAP)
            .unwrap();

        store.append_event(other, name, &payload).unwrap();
        for (index, (other_name, other_payload)) in events.iter().enumerate() {
            if !fire.contains(&index) {
                store.append_event(id, other_name, other_payload).unwrap();
            }
        }
        assert!(due(&store, "surveyor").is_empty(), "{suffix} fired early");
        assert_eq!(
            store.commitment(added.id).unwrap().state,
            CommitmentState::Open
        );

        let event = store.append_event(id, name, &payload).unwrap();
        store.append_event(id, name, &payload).unwrap();
        let posts = due(&store, "surveyor");
        assert_eq!(posts.len(), 1, "{suffix}");
        let post = &posts[0];
        assert_eq!(post.sender, "yardd");
        assert_eq!(post.ticket, Some(id));
        assert_eq!(
            below(post),
            format!(
                "C-{}: look\ntrigger: ticket:{id}:{suffix}\nevent: {name}",
                added.id
            )
        );
        let fired = store.commitment(added.id).unwrap();
        assert_eq!(fired.state, CommitmentState::Fired);
        assert_eq!(fired.fired_at, Some(event.at));
        assert_eq!(fired.fired_post, Some(post.id));
    }
}

#[test]
fn two_commitments_on_one_event_both_fire() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let a = store
        .add_commitment("surveyor", &format!("ticket:{id}:merged"), "a", CAP)
        .unwrap();
    let b = store
        .add_commitment("flywheel", &format!("ticket:{id}:merged"), "b", CAP)
        .unwrap();
    store
        .append_event(id, "merge.done", &json!({"pr": 1, "commit": "c"}))
        .unwrap();
    assert_eq!(due(&store, "surveyor").len(), 1);
    assert_eq!(due(&store, "flywheel").len(), 1);
    assert_eq!(
        due(&store, "surveyor")[0].headline(),
        "surveyor has owed a reply here for 1 minute"
    );
    for c in [a, b] {
        assert_eq!(
            store.commitment(c.id).unwrap().state,
            CommitmentState::Fired
        );
    }
}
