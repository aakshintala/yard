//! A linked owner decision in the brief needs the normal model.

use super::*;

#[test]
fn an_unseen_owner_decision_on_a_linked_ticket_moves_a_park_to_normal() {
    let h = harness(&entry("park.job_failed", "model-b-park"));
    let subject = ticket(&h.store, "subject", &[]).id;
    let linked = ticket(&h.store, "dependency", &[]).id;
    h.store.block(subject, linked).unwrap();
    let decision = h
        .store
        .new_post_with(
            &NewPost {
                sender: OWNER.to_string(),
                addressee: Some("surveyor".to_string()),
                kind: PostKind::Decision,
                ticket: Some(linked),
                reply_to: None,
                body: "Read at: none.\nKeep the dependency unchanged.".to_string(),
            },
            &[],
            (None, None),
            Some(&NewReach::default()),
        )
        .unwrap();
    h.park(subject);
    let [id] = h.tick().try_into().unwrap();
    let spec = h.jobs.started().pop().unwrap();
    assert!(
        spec.brief
            .contains(&format!("P-{} on {linked} by owner", decision.id)),
        "{}",
        spec.brief
    );
    assert_on(&h, id, NORMAL);
    assert_eq!(key_of(&h, id).as_deref(), Some("normal"));
}
