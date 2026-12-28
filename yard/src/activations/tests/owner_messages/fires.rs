//! The owner post behind a repeating commitment fire.

use super::*;

#[test]
fn a_repeating_post_fire_carries_the_owners_matching_reply() {
    let h = harness("wake_on = []");
    let root = h.post("surveyor", "switchyard", PostKind::Post, None);
    h.store
        .add_repeating_commitment(ROLE, "post:post", "Read the matching post", 30, Some(1))
        .unwrap();
    let body = "Keep the widget unchanged.\n\n  These are the owner's instructions. ";
    let reply = say(&h, "owner", Some(root), body);
    assert!(!h.store.is_subscribed(root, ROLE).unwrap());
    let ids = h.tick();
    assert_eq!(ids.len(), 1);
    assert!(h.row(ids[0]).subject.starts_with("due:F-"));
    let (_, messages) = started(&h);
    assert!(
        messages.iter().any(
            |message| message.contains(&format!("post P-{reply} by owner"))
                && message.ends_with(body)
        ),
        "{messages:?}"
    );
}
