//! Failed-run settlement and recovery for new requests and repeating fires.

use super::*;

// Findings 46, 49 and 50: exercise the restart and its exhausted alert.
fn fail_twice(h: &Harness, first: i64, exit: crate::store::Exit) {
    h.store
        .end_activation(first, exit, &Default::default())
        .unwrap();
    let retries: Vec<_> = h
        .rows()
        .into_iter()
        .filter(|row| row.retry_of == Some(first))
        .collect();
    assert_eq!(retries.len(), 1);
    assert!(h.alerts().is_empty());
    h.store
        .end_activation(retries[0].id, exit, &Default::default())
        .unwrap();
    assert_eq!(
        h.rows()
            .iter()
            .filter(|row| row.retry_of == Some(retries[0].id))
            .count(),
        0
    );
    assert!(h.alerts().iter().any(|alert| alert.contains("twice")));
}

#[test]
fn a_new_request_needs_a_new_reply_before_failure_is_settled() {
    for answered in [false, true] {
        for exit in [
            crate::store::Exit::Job { succeeded: false },
            crate::store::Exit::Timeout,
        ] {
            let h = harness("");
            let root = h.post("owner", ROLE, PostKind::Post, None);
            h.tick();
            h.post(ROLE, "", PostKind::Post, Some(root));
            h.tick();
            // Deliberately no clock advance: IDs order the old answer and request.
            h.post("owner", ROLE, PostKind::Post, Some(root));
            h.jobs.hold(true);
            let [run] = h.tick().try_into().unwrap();
            if answered {
                h.post(ROLE, "", PostKind::Post, Some(root));
                // A later writer is follow-up, not the initiating cutoff.
                h.clock.advance(Duration::from_secs(1));
                h.post("owner", ROLE, PostKind::Post, Some(root));
                if matches!(exit, crate::store::Exit::Timeout) {
                    // A reply is not a settled declaration on a timeout.
                    fail_twice(&h, run, exit);
                } else {
                    h.store
                        .end_activation(run, exit, &Default::default())
                        .unwrap();
                    assert!(!h.rows().iter().any(|row| row.retry_of == Some(run)));
                    assert!(h.alerts().is_empty());
                }
            } else {
                fail_twice(&h, run, exit);
            }
        }
    }
}

#[test]
fn a_closed_standup_does_not_answer_an_ordinary_runs_pending_owner_post() {
    use super::standup::{opened, say, two};
    let mut h = two("");
    let (_, _, root) = opened(&mut h);
    h.store.resolve_topic(root.id, ROLE, None).unwrap();
    say(&h, "owner", &[], root.id, "First request").unwrap();
    h.tick();
    let run = h
        .rows()
        .into_iter()
        .find(|row| {
            row.role == ROLE && row.subject == format!("topic:{}", root.id) && row.standup.is_none()
        })
        .unwrap();
    assert_eq!(run.state, ActivationState::Running);
    let second = say(&h, "owner", &[], root.id, "Second unanswered request").unwrap();
    assert!(
        h.store
            .pending_sends()
            .unwrap()
            .iter()
            .any(|send| send.item == format!("P-{second}"))
    );
    h.store
        .end_activation(
            run.id,
            crate::store::Exit::Job { succeeded: false },
            &Default::default(),
        )
        .unwrap();
    let retry = h
        .rows()
        .into_iter()
        .find(|row| row.retry_of == Some(run.id))
        .unwrap();
    assert_eq!(retry.state, ActivationState::Queued);
    h.tick();
    assert!(h.jobs.started().iter().any(|job| {
        job.activation
            .as_ref()
            .unwrap()
            .owner_messages
            .iter()
            .any(|message| message.contains("Second unanswered request"))
    }));
    h.store
        .end_activation(
            retry.id,
            crate::store::Exit::Job { succeeded: false },
            &Default::default(),
        )
        .unwrap();
    assert!(h.alerts().iter().any(|alert| alert.contains("twice")));
}

#[test]
fn a_repeating_closed_ticket_fire_keeps_its_retry_and_alert() {
    for exit in [
        crate::store::Exit::Job { succeeded: false },
        crate::store::Exit::Timeout,
    ] {
        let h = harness("");
        h.jobs.hold(true);
        let commitment = h
            .store
            .add_repeating_commitment(ROLE, "ticket:*:closed", "report", 30, Some(1))
            .unwrap();
        let id = ticket(&h.store, "close", &[]).id;
        let lease = Duration::from_secs(60);
        h.store.claim(id, "lane", lease).unwrap();
        h.store
            .finish_ticket(
                crate::store::Held {
                    ticket: id,
                    holder: "lane",
                    lease,
                },
                None,
                |_| Ok(("after_merge.done".to_string(), json!({}))),
            )
            .unwrap();
        let [run] = h.tick().try_into().unwrap();
        assert!(h.row(run).subject.starts_with("due:F-"));
        assert_eq!(h.row(run).ticket, Some(id));
        fail_twice(&h, run, exit);
        assert_eq!(
            h.store.commitment(commitment.id).unwrap().state,
            crate::store::CommitmentState::Open
        );
    }
}
