//! The run before a status note: what starts one, what leaves a park alone,
//! and the note that follows its end (t-1772).

use std::sync::Arc;

use serde_json::json;

use super::tests::{activating, end, note_now};
use super::*;
use crate::store::testing::{execute, ticket};
use crate::store::{
    Activation, DecisionKind, EndReason, Ended, Exit, NewPost, PostKind, SubjectKind,
};
use crate::values::clock::fake::FakeClock;

const REPO: &str = "example/widgets";
const ROLE: &str = "flywheel";

/// Park `id` for the role, and end the park's own activation when it has one.
fn parked(store: &Store, id: TicketId, reason: &str) {
    let payload =
        json!({"step": "build", "reason": reason, "seen": "ci red", "logs": [], "for": ROLE});
    store.append_event(id, "parked", &payload).unwrap();
    execute(
        store,
        "UPDATE activations SET state = 'ended', end_reason = 'settled'
         WHERE subject_kind = 'park' AND ticket = ?1",
        [id.0],
    );
}

fn one_park() -> (Store, Arc<FakeClock>, TicketId) {
    let (store, clock) = activating();
    let id = ticket(&store, "Fix the socket path", &[]).id;
    parked(&store, id, "ci_failed");
    (store, clock, id)
}

fn kind(store: &Store, activation: i64) -> SubjectKind {
    store
        .activation(activation)
        .unwrap()
        .subject()
        .unwrap()
        .kind
}

/// What a run before `REPO`'s note would be given now.
fn items(store: &Store) -> String {
    store.prep_items(REPO, ROLE).unwrap().concat()
}

fn notes(store: &Store) -> Vec<Activation> {
    store
        .activations(None, None)
        .unwrap()
        .into_iter()
        .filter(|row| row.subject.starts_with("status:"))
        .collect()
}

fn ask_owner(store: &Store, id: TicketId) {
    let body = json!({
        "topic": "widgets", "keep_list": false, "title": "Approve the change?",
        "context": ["It is large."], "options": [
            {"key": "A", "label": "Ship it", "recommended": true}],
        "recommendation": "Approve."
    });
    store
        .new_post(&NewPost {
            sender: ROLE.to_string(),
            addressee: Some(OWNER.to_string()),
            kind: PostKind::Question,
            ticket: Some(id),
            reply_to: None,
            body: body.to_string(),
        })
        .unwrap();
}

#[test]
fn a_park_starts_the_preparation_run_and_its_end_queues_one_note() {
    let (store, _, id) = one_park();
    let prep = store.note_status(REPO, OWNER).unwrap();
    assert_eq!(kind(&store, prep), SubjectKind::StatusPrep);
    let row = store.status_prep(1).unwrap();
    assert_eq!(
        (
            row.repo.as_str(),
            row.role.as_str(),
            row.by.as_str(),
            row.note
        ),
        (REPO, ROLE, OWNER, None)
    );
    assert!(items(&store).starts_with(&format!(
        "- Park: {id} Fix the socket path: `ci_failed`, since "
    )));
    assert!(notes(&store).is_empty());
    // While it is live, no second run and no note starts.
    let error = store.note_status(REPO, OWNER).unwrap_err().to_string();
    assert!(
        error.contains(&format!("preparation run, A-{prep}")),
        "{error}"
    );
    assert!(store.queue_due_status(4).unwrap().is_empty());
    store.queue_missed_status_notes().unwrap();
    assert!(notes(&store).is_empty());

    store
        .end_activation(prep, Exit::Job { succeeded: true }, &Ended::default())
        .unwrap();
    let [note] = notes(&store).try_into().unwrap();
    assert_eq!(store.status_prep(1).unwrap().note, Some(1));
    assert_eq!(store.status_note(1).unwrap().by, OWNER);
    // The note is live now, and is the one named.
    let error = store.note_status(REPO, OWNER).unwrap_err().to_string();
    assert!(error.contains(&format!("A-{}", note.id)), "{error}");
    store.queue_missed_status_notes().unwrap();
    assert_eq!(notes(&store).len(), 1);
}

#[test]
fn every_end_of_a_preparation_run_queues_the_note_and_restarts_nothing() {
    for (exit, reason) in [
        (Exit::Job { succeeded: true }, EndReason::Settled),
        (Exit::Job { succeeded: false }, EndReason::Failed),
        (Exit::Timeout, EndReason::Timeout),
        (Exit::Stopped, EndReason::Stopped),
        (Exit::Interrupted, EndReason::Interrupted),
        (Exit::Compacted, EndReason::Compacted),
    ] {
        let (store, _, _) = one_park();
        let prep = store.note_status(REPO, OWNER).unwrap();
        let ended = store.end_activation(prep, exit, &Ended::default()).unwrap();
        assert_eq!(ended.end_reason, Some(reason));
        assert_eq!(notes(&store).len(), 1, "{reason:?}");
        let preps = store.activations(None, None).unwrap();
        let preps = preps
            .iter()
            .filter(|row| row.subject.starts_with("status_prep:"));
        assert_eq!(preps.count(), 1, "{reason:?}");
    }
}

#[test]
fn a_queued_preparation_run_that_is_stopped_is_followed_by_the_note() {
    let (store, _, _) = one_park();
    let prep = store.note_status(REPO, OWNER).unwrap();
    store.stop_activation(prep).unwrap();
    assert_eq!(notes(&store).len(), 1);
}

#[test]
fn a_preparation_run_that_ended_with_no_note_gets_it_later_and_once() {
    let (store, _, _) = one_park();
    let prep = store.note_status(REPO, OWNER).unwrap();
    end(&store, prep);
    // Until then it still holds the repo's place.
    assert!(store.note_status(REPO, OWNER).is_err());
    store.queue_missed_status_notes().unwrap();
    store.queue_missed_status_notes().unwrap();
    assert_eq!(notes(&store).len(), 1);
}

#[test]
fn with_no_park_and_no_repeat_the_note_starts_at_once() {
    let (store, _) = activating();
    let id = ticket(&store, "Fix the socket path", &[]).id;
    store
        .append_event(id, "ci.tests_failed", &json!({}))
        .unwrap();
    let [scheduled] = store.queue_due_status(4).unwrap().try_into().unwrap();
    assert_eq!(kind(&store, scheduled), SubjectKind::Status);
    end(&store, scheduled);
    let asked = store.note_status(REPO, OWNER).unwrap();
    assert_eq!(kind(&store, asked), SubjectKind::Status);
}

#[test]
fn a_park_whose_own_activation_is_live_is_left_to_it() {
    let (store, _, id) = one_park();
    parked(&store, id, "ci_failed");
    assert!(items(&store).contains("- Repeat: "));
    store
        .insert_activation(
            ROLE,
            Subject::of(SubjectKind::Park, Some(1)),
            Some(id),
            false,
            "yardd",
            None,
            None,
        )
        .unwrap();
    assert_eq!(items(&store), "");
}

#[test]
fn a_park_another_name_takes_starts_nothing() {
    let (store, _) = activating();
    let id = ticket(&store, "Fix the socket path", &[]).id;
    let payload = json!({"step": "build", "reason": "ci_failed", "for": OWNER});
    store.append_event(id, "parked", &payload).unwrap();
    assert_eq!(items(&store), "");
}

#[test]
fn a_park_with_a_recorded_wait_starts_none_until_the_wait_ends_or_it_parks_anew() {
    // A question to the owner.
    let (store, clock, id) = one_park();
    ask_owner(&store, id);
    assert_eq!(items(&store), "");
    let note = store.note_status(REPO, OWNER).unwrap();
    assert_eq!(kind(&store, note), SubjectKind::Status);
    clock.step(Timestamp(11 * DAY_MS));
    store.append_event(id, "unparked", &json!({})).unwrap();
    clock.step(Timestamp(11 * DAY_MS + 1));
    parked(&store, id, "job_failed");
    assert!(items(&store).contains("- Park: "), "{}", items(&store));

    // A commitment of the role.
    let (store, _, id) = one_park();
    let trigger = format!("ticket:{id}:merged");
    let promise = store
        .add_commitment(ROLE, &trigger, "check it", 30)
        .unwrap();
    assert_eq!(items(&store), "");
    execute(
        &store,
        "UPDATE commitments SET state = 'dropped' WHERE id = ?1",
        [promise.id],
    );
    assert!(items(&store).contains("- Park: "));

    // A fired commitment that is not done yet is still open.
    execute(
        &store,
        "UPDATE commitments SET state = 'fired' WHERE id = ?1",
        [promise.id],
    );
    assert_eq!(items(&store), "");
    execute(
        &store,
        "UPDATE commitments SET state = 'done' WHERE id = ?1",
        [promise.id],
    );
    assert!(items(&store).contains("- Park: "));

    // A stop's `--until`.
    execute(
        &store,
        "INSERT INTO park_untils (ticket_id, trigger, stopped_by, set_seq, set_post, set_at)
         VALUES (?1, 'x', 'flywheel', 0, 0, 0)",
        [id.0],
    );
    assert_eq!(items(&store), "");
}

/// A question written as a reply, before `yard post` refused that, behind
/// an unresolved alert about another ticket.
#[test]
fn a_stored_question_behind_an_alert_is_still_a_wait() {
    let (store, _, id) = one_park();
    let other = ticket(&store, "Another", &[]).id;
    let alert = store
        .new_post(&NewPost {
            sender: ROLE.to_string(),
            addressee: Some(OWNER.to_string()),
            kind: PostKind::Alert,
            ticket: Some(other),
            reply_to: None,
            body: "The runner is full.".to_string(),
        })
        .unwrap();
    execute(
        &store,
        "INSERT INTO posts (topic, reply_to, sender, addressee, kind, ticket, body, at)
         VALUES (?1, ?1, 'flywheel', 'owner', 'question', ?2, 'Ship it?', ?3)",
        rusqlite::params![alert.id, id.0, alert.at.0],
    );
    let question = |topic: &crate::store::Topic| {
        let mut replies = topic.replies.iter();
        replies.any(|post| post.kind == PostKind::Question)
    };
    assert!(question(&store.topic(alert.id).unwrap()));
    assert_eq!(items(&store), "");
}

#[test]
fn the_roles_own_stop_starts_none_nor_does_its_repeat() {
    let (store, _) = activating();
    let id = ticket(&store, "Stopped by the role", &[]).id;
    let payload = json!({"step": "build", "reason": "stopped", "stopped_by": ROLE, "for": ROLE});
    for _ in 0..2 {
        store.append_event(id, "parked", &payload).unwrap();
    }
    assert_eq!(store.parks().unwrap()[0].taker, ROLE);
    assert_eq!(items(&store), "");
    let note = store.note_status(REPO, OWNER).unwrap();
    assert_eq!(kind(&store, note), SubjectKind::Status);
}

#[test]
fn expired_owner_answer_no_longer_marks_or_excludes_a_park() {
    use crate::store::{Life, OwnerSaid, Terms};

    let (store, clock, id) = one_park();
    let now = store.now();
    store
        .record_owner_said_with(
            &OwnerSaid {
                ticket: Some(id),
                topic: None,
                text: "Leave it parked",
                recorded_by: ROLE,
                said_at: now,
            },
            &Terms {
                life: Life::Until,
                until: Some(Timestamp(now.0 + HOUR_MS)),
                ..Terms::default()
            },
        )
        .unwrap();
    assert_eq!(items(&store), "");
    let activation = note_now(&store);
    let subject = store.activation(activation).unwrap().subject;
    let note = store
        .status_note(subject.strip_prefix("status:").unwrap().parse().unwrap())
        .unwrap();
    let pack = store.status_facts(&note).unwrap();
    assert!(
        pack.contains("[owner's decision since: Leave it parked]"),
        "{pack}"
    );
    clock.step(Timestamp(now.0 + HOUR_MS + 1));
    let pack = store.status_facts(&note).unwrap();
    assert!(!pack.contains("[owner's decision since:"), "{pack}");
    assert!(
        items(&store).contains(&format!("- Park: {id} ")),
        "{}",
        items(&store)
    );
}

#[test]
fn a_park_the_owner_chose_starts_none_and_a_journal_line_is_no_wait() {
    let (store, _) = activating();
    let id = ticket(&store, "Stopped by hand", &[]).id;
    let payload = json!({"step": "build", "reason": "stopped", "stopped_by": OWNER, "for": ROLE});
    store.append_event(id, "parked", &payload).unwrap();
    execute(
        &store,
        "UPDATE activations SET state = 'ended', end_reason = 'settled'",
        [],
    );
    assert_eq!(items(&store), "");

    let (store, _, id) = one_park();
    execute(
        &store,
        "INSERT INTO journal (role, ticket, text, at) VALUES ('flywheel', ?1, 'left', 0)",
        [id.0],
    );
    assert!(items(&store).contains("- Park: "));
    store
        .record_decision(id, DecisionKind::Owner, "Leave it.", None, None, None)
        .unwrap();
    assert_eq!(items(&store), "");
}

#[test]
fn a_repeat_counts_until_a_settled_note_has_seen_its_newest() {
    let (store, _) = activating();
    let id = ticket(&store, "Flaky", &[]).id;
    let fail = || {
        store
            .append_event(
                id,
                "check.failed",
                &json!({"tests": ["paths::spaces"], "log": ""}),
            )
            .unwrap();
    };
    fail();
    assert_eq!(items(&store), "");
    fail();
    let said = items(&store);
    assert!(
        said.starts_with(&format!(
            "- Repeat: {id} Flaky: check.failed 2 times. Newest: "
        )),
        "{said}"
    );
    let note = note_now(&store);
    end(&store, note);
    assert_eq!(items(&store), "");
    fail();
    assert!(items(&store).contains("check.failed 3 times"));
}

#[test]
fn a_waiting_park_keeps_its_repeated_failure_but_not_its_repeated_stop() {
    let (store, _, id) = one_park();
    parked(&store, id, "ci_failed");
    for _ in 0..2 {
        store
            .append_event(id, "wait_ci.failed", &json!({}))
            .unwrap();
    }
    ask_owner(&store, id);
    let said = items(&store);
    assert!(said.contains("wait_ci.failed 2 times"), "{said}");
    assert!(!said.contains("parked `ci_failed`"), "{said}");
}

#[test]
fn a_preparation_runs_journal_line_is_on_the_ticket_it_opens_with() {
    let (store, _, id) = one_park();
    let prep = store.note_status(REPO, OWNER).unwrap();
    let store = store.with_activation(prep, ROLE);
    let on = |text: &str| store.add_journal(text, None).unwrap().ticket;
    assert_eq!(
        on(&format!("{id}: the runner was full; unparked")),
        Some(id)
    );
    assert_eq!(on("t-99999: no such ticket"), None);
    assert_eq!(on("Nothing to add"), None);
    let store = store.without_activation();
    end(&store, prep);
    store.queue_missed_status_notes().unwrap();
    let pack = store.status_facts(&store.status_note(1).unwrap()).unwrap();
    assert!(pack.contains("the runner was full; unparked"), "{pack}");
}

/// The clock stands still, so each wait and each release share a
/// millisecond and only their order tells them apart.
#[test]
fn a_wait_written_before_a_release_or_a_new_reason_in_one_millisecond_holds_no_later_park() {
    let release = |store: &Store, id| {
        store.append_event(id, "unparked", &json!({})).unwrap();
        parked(store, id, "job_failed");
    };
    let replace = |store: &Store, id| parked(store, id, "job_failed");
    let promise = |store: &Store, id: TicketId| {
        let trigger = format!("ticket:{id}:merged");
        store
            .add_commitment(ROLE, &trigger, "check it", 30)
            .unwrap();
    };
    for anew in [&release as &dyn Fn(&Store, TicketId), &replace] {
        for wait in [&ask_owner as &dyn Fn(&Store, TicketId), &promise] {
            let (store, _, id) = one_park();
            wait(&store, id);
            assert_eq!(items(&store), "");
            anew(&store, id);
            assert!(items(&store).contains("- Park: "), "{}", items(&store));
            // One written after it, in the same millisecond, is its wait.
            wait(&store, id);
            assert_eq!(items(&store), "");
        }
    }
}

#[test]
fn a_pending_until_holds_only_the_park_it_was_set_with() {
    let until = |store: &Store, id: TicketId| {
        execute(
            store,
            "INSERT INTO park_untils (ticket_id, trigger, stopped_by, set_seq, set_post, set_at)
             SELECT ?1, 'x', 'flywheel', MAX(seq), 0, 0 FROM events",
            [id.0],
        );
    };
    for released in [true, false] {
        let (store, _, id) = one_park();
        // Set as a stop sets it: before that stop is recorded.
        until(&store, id);
        parked(&store, id, "stopped_by_role");
        parked(&store, id, "stopped_by_role");
        assert_eq!(items(&store), "");
        // No dispatcher tick has settled the row yet.
        if released {
            store.append_event(id, "unparked", &json!({})).unwrap();
        }
        parked(&store, id, "job_failed");
        assert!(items(&store).contains("- Park: "), "{}", items(&store));
    }
    // Set on a ticket already parked, with no new stop.
    let (store, _, id) = one_park();
    until(&store, id);
    assert_eq!(items(&store), "");
}
