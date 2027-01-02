//! Tests of tickets, their dependency edges and the ready list.
//!
//! Holds: the tests of `store/tickets.rs`.
//!
//! Edit it for: a test of what `store/tickets.rs` does.

use super::*;
use crate::store::Held;
use crate::store::testing::{new_ticket, store, ticket};
use std::time::Duration;

#[test]
fn closing_a_merged_ticket_without_its_repo_keeps_its_owner_question() {
    use crate::store::{NewPost, PostKind};
    let (mut store, _) = store();
    let id = ticket(&store, "merged", &[]).id;
    store
        .append_event(id, "merge.done", &serde_json::json!({}))
        .unwrap();
    let question = store
        .new_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Question,
            ticket: Some(id),
            reply_to: None,
            body: serde_json::json!({"topic": "yard", "title": "Check it", "context": [],
            "options": [{"key": "A", "label": "Fine", "recommended": false,
            "for": [], "against": []}], "recommendation": "R"})
            .to_string(),
        })
        .unwrap()
        .id;
    assert!(store.topic(question).unwrap().open);
    store
        .append_event(
            id,
            "close.requested",
            &serde_json::json!({"reason": "done"}),
        )
        .unwrap();
    for _ in 0..100 {
        store
            .append_event(id, "padding", &serde_json::json!({}))
            .unwrap();
    }
    let operation = crate::store::testing::count_operation(&mut store);
    store.close_without_repo(id).unwrap();
    assert!(operation.taken().event_rows < 150);
    drop(operation);
    assert!(
        store.topic(question).unwrap().open,
        "merged ticket's question was withdrawn"
    );
}

#[test]
fn returned_ticket_reopened_by_a_sighting_is_not_still_closing() {
    let (store, _) = store();
    let id = ticket(&store, "flake", &[]).id;
    let on = ticket(&store, "sighting", &[]).id;
    let claim = store.claim(id, "lane", Duration::from_secs(60)).unwrap();
    store
        .close_returned(id, &claim, "surveyor", "return", "test")
        .unwrap();
    assert!(store.reopen_sighted(id, "test", on).unwrap());
    assert!(!store.close_requested().unwrap().contains(&id));
}

#[test]
fn reopened_ticket_needs_a_new_push_to_pass_its_blocker() {
    let (store, _) = store();
    let id = ticket(&store, "flake", &[]).id;
    let on = ticket(&store, "sighting", &[]).id;
    store
        .append_event(id, "push.done", &serde_json::json!({}))
        .unwrap();
    store.close_ticket(id).unwrap();
    assert!(store.reopen_sighted(id, "test", on).unwrap());
    store.block(id, on).unwrap();
    assert!(!store.blocker_allows_pass(id).unwrap());
    assert!(
        !store
            .ready_ordered()
            .unwrap()
            .iter()
            .any(|(ticket, _)| ticket.id == id)
    );
    assert!(store.claim(id, "lane", Duration::from_secs(60)).is_err());
}

#[test]
fn a_blocker_added_after_the_pass_began_refuses_the_next_job() {
    use crate::values::runner::JobKind;
    let (store, _) = store();
    let id = ticket(&store, "work", &[]).id;
    let on = ticket(&store, "first", &[]).id;
    let lease = Duration::from_secs(60);
    store.claim(id, "lane", lease).unwrap();
    let run = store.start_run(id, "lane").unwrap();
    let held = crate::store::Held {
        ticket: id,
        holder: "lane",
        lease,
    };
    store.block(id, on).unwrap();
    assert!(matches!(
        store.reserve_job(held, run, JobKind::Build, true),
        Err(StoreError::Blocked { .. })
    ));
    assert!(matches!(
        store.reserve_review_job(held, run, JobKind::Review, None, 0, true),
        Err(StoreError::Blocked { .. })
    ));
    assert_eq!(store.unfinished_jobs(id).unwrap(), []);
    // A close job starts whatever blocks the ticket.
    store.reserve_job(held, run, JobKind::Check, false).unwrap();
}

#[test]
fn returning_a_reopened_unmerged_run_withdraws_its_question() {
    use crate::store::{NewPost, PostKind};
    let (store, _) = store();
    let id = ticket(&store, "flake", &[]).id;
    let on = ticket(&store, "sighting", &[]).id;
    store
        .append_event(id, "merge.done", &serde_json::json!({}))
        .unwrap();
    store.close_ticket(id).unwrap();
    assert!(store.reopen_sighted(id, "test", on).unwrap());
    let question = store
        .new_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Question,
            ticket: Some(id),
            reply_to: None,
            body: serde_json::json!({"topic": "yard", "title": "Check it", "context": [],
            "options": [{"key": "A", "label": "Fine", "recommended": false,
            "for": [], "against": []}], "recommendation": "R"})
            .to_string(),
        })
        .unwrap()
        .id;
    let claim = store.claim(id, "lane", Duration::from_secs(60)).unwrap();
    store
        .close_returned(id, &claim, "surveyor", "return", "test")
        .unwrap();
    assert!(!store.topic(question).unwrap().open);
}

#[test]
fn a_held_close_is_requested_again_after_its_workflow_park_is_released() {
    let (store, _) = store();
    let id = ticket(&store, "held close", &[]).id;
    store
        .append_event(
            id,
            "close.requested",
            &serde_json::json!({"reason": "abandon", "by": "owner"}),
        )
        .unwrap();
    assert!(store.close_requested().unwrap().contains(&id));
    store
        .append_event(id, "close.held", &serde_json::json!({}))
        .unwrap();
    store
        .append_event(id, "parked", &serde_json::json!({"reason": "workflow_edit", "step": "after_merge", "seen": "", "logs": []}))
        .unwrap();
    assert!(!store.close_requested().unwrap().contains(&id));
    store
        .append_event(id, "unparked", &serde_json::json!({"by": "owner"}))
        .unwrap();
    assert!(
        store.close_requested().unwrap().contains(&id),
        "a released workflow save must keep its close request"
    );
}

#[test]
fn a_close_parked_for_another_reason_at_after_merge_stays_out_once_unparked() {
    let (store, _) = store();
    let id = ticket(&store, "failed close", &[]).id;
    store
        .append_event(
            id,
            "close.requested",
            &serde_json::json!({"reason": "abandon", "by": "owner"}),
        )
        .unwrap();
    store
        .append_event(id, "parked", &serde_json::json!({"reason": "job_failed", "step": "after_merge", "seen": "", "logs": []}))
        .unwrap();
    assert!(!store.close_requested().unwrap().contains(&id));
    store
        .append_event(id, "unparked", &serde_json::json!({"by": "owner"}))
        .unwrap();
    assert!(!store.close_requested().unwrap().contains(&id));
}

#[test]
fn a_close_stopped_by_the_owner_stays_out_once_unparked() {
    let (store, _) = store();
    let id = ticket(&store, "stopped close", &[]).id;
    store
        .append_event(
            id,
            "close.requested",
            &serde_json::json!({"reason": "abandon", "by": "owner"}),
        )
        .unwrap();
    store
        .append_event(
            id,
            "parked",
            &serde_json::json!({"reason": "stopped", "step": "build", "seen": "", "logs": []}),
        )
        .unwrap();
    assert!(!store.close_requested().unwrap().contains(&id));
    store
        .append_event(id, "unparked", &serde_json::json!({"by": "owner"}))
        .unwrap();
    assert!(!store.close_requested().unwrap().contains(&id));
}

#[test]
fn a_workflow_save_release_does_not_end_a_close_a_later_failed_park_ends() {
    let (store, _) = store();
    let id = ticket(&store, "released then failed", &[]).id;
    store
        .append_event(
            id,
            "close.requested",
            &serde_json::json!({"reason": "abandon", "by": "owner"}),
        )
        .unwrap();
    store
        .append_event(id, "parked", &serde_json::json!({"reason": "workflow_edit", "step": "after_merge", "seen": "", "logs": []}))
        .unwrap();
    store
        .append_event(id, "unparked", &serde_json::json!({"by": "owner"}))
        .unwrap();
    assert!(store.close_requested().unwrap().contains(&id));
    store
        .append_event(id, "parked", &serde_json::json!({"reason": "job_failed", "step": "after_merge", "seen": "", "logs": []}))
        .unwrap();
    assert!(!store.close_requested().unwrap().contains(&id));
}
#[test]
fn a_new_ticket_gets_the_next_id_and_reads_back() {
    let (store, _) = store();
    let first = ticket(&store, "first", &[]);
    let second = store
        .new_ticket(&NewTicket {
            github_issue: Some(IssueNumber(41)),
            kind: TicketKind::Sweep,
            internal: true,
            ..new_ticket("second", &[])
        })
        .unwrap();
    assert_eq!(first.id, TicketId(1));
    assert_eq!(second.id, TicketId(2));
    assert_eq!(store.ticket(second.id).unwrap(), second);
    assert_eq!(second.github_issue, Some(IssueNumber(41)));
    assert_eq!(second.kind, TicketKind::Sweep);
    assert!(second.internal);
    assert_eq!(store.list_tickets().unwrap(), vec![first, second]);
}

#[test]
fn a_missing_ticket_or_blocker_is_an_error() {
    let (store, _) = store();
    assert!(matches!(
        store.ticket(TicketId(9)),
        Err(StoreError::NoTicket(TicketId(9)))
    ));
    assert!(matches!(
        store.new_ticket(&new_ticket("blocked", &[TicketId(9)])),
        Err(StoreError::NoTicket(TicketId(9)))
    ));
    assert_eq!(store.list_tickets().unwrap(), Vec::new());
}

/// t-1188: a merged ticket's waiting questions to the owner stay, so its
/// post-merge checks survive; a close with no merge withdraws them.
#[test]
fn finishing_withdraws_the_owners_waiting_questions_only_when_told() {
    use crate::store::{NewPost, PostKind};

    let (store, _) = store();
    let lease = Duration::from_secs(60);
    let ask = |ticket: TicketId| {
        let body = serde_json::json!({"topic": "yard", "title": "Check it", "context": [],
            "options": [{"key": "A", "label": "Fine", "recommended": false,
            "for": [], "against": []}], "recommendation": "R"});
        store
            .new_post(&NewPost {
                sender: "yardd".to_string(),
                addressee: Some("owner".to_string()),
                kind: PostKind::Question,
                ticket: Some(ticket),
                reply_to: None,
                body: body.to_string(),
            })
            .unwrap()
            .id
    };
    let event = |_: &[TicketId]| Ok(("after_merge.done".to_string(), serde_json::json!({})));
    let merged = ticket(&store, "merged", &[]).id;
    let closed = ticket(&store, "closed", &[]).id;
    let (kept, withdrawn) = (ask(merged), ask(closed));
    for (id, line) in [(merged, None), (closed, Some("Withdrawn: t-2 closed"))] {
        store.claim(id, "lane-a", lease).unwrap();
        let held = Held {
            ticket: id,
            holder: "lane-a",
            lease,
        };
        store.finish_ticket(held, line, event).unwrap();
    }

    assert!(store.topic(kept).unwrap().open);
    let topic = store.topic(withdrawn).unwrap();
    assert!(!topic.open);
    assert_eq!(topic.replies.last().unwrap().body, "Withdrawn: t-2 closed");
}

#[test]
fn finishing_closes_the_ticket_records_it_and_frees_the_claim_or_does_none_of_them() {
    use std::time::Duration;

    let (store, clock) = store();
    let base = ticket(&store, "base", &[]).id;
    let blocked = ticket(&store, "blocked", &[base]).id;
    let lease = Duration::from_secs(60);
    let held = Held {
        ticket: base,
        holder: "lane-a",
        lease,
    };
    let event = |unblocked: &[TicketId]| {
        let payload = serde_json::json!({ "unblocked": unblocked });
        Ok(("after_merge.done".to_string(), payload))
    };

    // Without the claim nothing happens: the ticket stays open.
    store.claim(base, "lane-a", lease).unwrap();
    clock.advance(lease);
    assert!(matches!(
        store.finish_ticket(held, None, event),
        Err(StoreError::ClaimLost { .. })
    ));
    assert_eq!(store.ticket(base).unwrap().state, TicketState::Open);
    assert_eq!(store.events(base).unwrap(), Vec::new());

    // Nor when the event cannot be built.
    store.claim(base, "lane-a", lease).unwrap();
    let broken = |_: &[TicketId]| Err(serde::de::Error::custom("no event"));
    assert!(store.finish_ticket(held, None, broken).is_err());
    assert_eq!(store.ticket(base).unwrap().state, TicketState::Open);

    assert_eq!(
        store.finish_ticket(held, None, event).unwrap(),
        vec![blocked]
    );
    assert_eq!(store.ticket(base).unwrap().state, TicketState::Closed);
    let events = store.events(base).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].payload, serde_json::json!({"unblocked": ["t-2"]}));
    // The claim is gone, not merely left to expire.
    let claims: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM claims", [], |row| row.get(0))
        .unwrap();
    assert_eq!(claims, 0);
}

#[test]
fn edges_can_be_added_and_removed_but_never_close_a_cycle() {
    let (store, _) = store();
    let a = ticket(&store, "a", &[]).id;
    let b = ticket(&store, "b", &[a]).id;
    let c = ticket(&store, "c", &[b]).id;

    for (blocked, by) in [(a, a), (a, b), (a, c)] {
        assert!(
            matches!(store.block(blocked, by), Err(StoreError::Cycle { .. })),
            "{blocked} by {by}"
        );
    }
    assert_eq!(store.open_blockers(a).unwrap(), Vec::new());
    assert!(matches!(
        store.block(a, TicketId(9)),
        Err(StoreError::NoTicket(TicketId(9)))
    ));

    store.block(c, a).unwrap();
    store.block(c, a).unwrap();
    assert_eq!(store.open_blockers(c).unwrap(), vec![a, b]);
    store.unblock(c, b).unwrap();
    store.unblock(c, b).unwrap();
    assert_eq!(store.open_blockers(c).unwrap(), vec![a]);
    // With the edge b -> a gone, a may now wait on c.
    store.unblock(b, a).unwrap();
    store.unblock(c, a).unwrap();
    store.block(a, c).unwrap();
    assert_eq!(store.open_blockers(a).unwrap(), vec![c]);
}

#[test]
fn a_role_sets_a_tier_and_the_event_names_the_role_and_a_closed_ticket_refuses() {
    let (store, _) = store();
    let id = ticket(&store, "base", &[]).id;
    assert_eq!(store.ticket(id).unwrap().tier, Tier::Normal);

    let row = store.set_tier(id, Tier::Deep, "surveyor").unwrap();
    assert_eq!(row.name, "tier.set");
    assert_eq!(
        row.payload,
        serde_json::json!({"tier": "deep", "by": "surveyor"})
    );
    assert_eq!(store.ticket(id).unwrap().tier, Tier::Deep);

    store.close_ticket(id).unwrap();
    assert!(matches!(
        store.set_tier(id, Tier::Small, "surveyor"),
        Err(StoreError::Closed(_))
    ));
    assert_eq!(store.ticket(id).unwrap().tier, Tier::Deep);
}

/// A ticket starts with no summary and not visible; `set_summary`
/// changes either alone, keeps the other, records what it replaced and
/// refuses a bad summary or a closed ticket.
#[test]
fn a_summary_and_visible_mark_are_set_one_at_a_time_and_keep_the_other() {
    let (store, _) = store();
    let id = ticket(&store, "t", &[]).id;
    let fresh = store.ticket(id).unwrap();
    assert_eq!((fresh.summary, fresh.visible), (None, false));
    store
        .set_summary(id, Some("Alerts come sooner"), None, "design")
        .unwrap();
    let marked = store.set_summary(id, None, Some(true), "design").unwrap();
    assert_eq!(marked.summary.as_deref(), Some("Alerts come sooner"));
    assert!(marked.visible);
    assert_eq!(marked.revision, 1);
    let rows = store.events(id).unwrap();
    let last = rows.last().unwrap();
    assert_eq!(last.name, TICKET_SUMMARY);
    assert_eq!(
        last.payload,
        serde_json::json!({"by": "design", "summary": "Alerts come sooner", "visible": false})
    );
    assert!(matches!(
        store.set_summary(id, Some(&"x".repeat(SUMMARY_MAX + 1)), None, "design"),
        Err(StoreError::Refused { .. })
    ));
    store.close_ticket(id).unwrap();
    assert!(matches!(
        store.set_summary(id, None, Some(false), "design"),
        Err(StoreError::Closed(_))
    ));
    assert!(store.ticket(id).unwrap().visible);
}

fn edit<'a>(at: i64, by: &'a str) -> TicketEdit<'a> {
    TicketEdit {
        at: Some(at),
        title: None,
        body: None,
        by,
        running: false,
    }
}

#[test]
fn an_edit_by_a_role_that_did_not_file_the_ticket_keeps_the_old_text_in_its_event() {
    let (mut store, _) = store();
    let blocker = ticket(&store, "blocker", &[]).id;
    let filed = store
        .new_ticket_by(Some("owner"), &new_ticket("Old title", &[blocker]))
        .unwrap();
    assert_eq!(filed.revision, 1);

    let (edited, row) = store
        .edit_ticket(
            filed.id,
            &TicketEdit {
                title: Some("New title"),
                ..edit(1, "flywheel")
            },
        )
        .unwrap();
    assert_eq!(
        (edited.title.as_str(), edited.body.as_str(), edited.revision),
        ("New title", filed.body.as_str(), 2)
    );
    assert_eq!(row.name, TICKET_EDITED);
    assert_eq!(
        row.payload,
        serde_json::json!({
            "ticket": filed.id, "by": "flywheel", "revision": 2,
            "title": "Old title", "body": filed.body,
        })
    );
    // The filer and the blockers are not text: an edit keeps them.
    assert_eq!(edited.filed_by, "owner");
    assert_eq!(store.open_blockers(filed.id).unwrap(), vec![blocker]);

    let (edited, _) = store
        .edit_ticket(
            filed.id,
            &TicketEdit {
                body: Some("A new body."),
                ..edit(2, "surveyor")
            },
        )
        .unwrap();
    assert_eq!(
        (edited.title.as_str(), edited.body.as_str(), edited.revision),
        ("New title", "A new body.", 3)
    );
    // Each revision's text can be had again.
    let at = |revision| store.ticket_text_at(filed.id, revision).unwrap();
    assert_eq!(at(1), Some(("Old title".to_string(), filed.body.clone())));
    assert_eq!(at(2), Some(("New title".to_string(), filed.body.clone())));
    assert_eq!(
        at(3),
        Some(("New title".to_string(), "A new body.".to_string()))
    );
    assert_eq!(at(4), None);
    for _ in 0..100 {
        store
            .append_event(filed.id, "padding", &serde_json::json!({}))
            .unwrap();
    }
    let operation = crate::store::testing::count_operation(&mut store);
    assert_eq!(
        store.ticket_text_at(filed.id, 1).unwrap(),
        Some(("Old title".to_string(), filed.body.clone()))
    );
    assert!(operation.taken().event_rows <= 2);
}

#[test]
fn an_edit_from_an_older_revision_is_refused_and_names_the_current_one() {
    let (store, _) = store();
    let id = ticket(&store, "base", &[]).id;
    let title = |title| TicketEdit {
        title: Some(title),
        ..edit(1, "surveyor")
    };
    store.edit_ticket(id, &title("first")).unwrap();
    // A second editor who read revision 1 does not also win.
    let refused = store.edit_ticket(id, &title("second")).unwrap_err();
    assert!(matches!(refused, StoreError::Refused { .. }), "{refused}");
    assert!(refused.to_string().contains("revision 2"), "{refused}");
    assert!(refused.to_string().contains("--at 2"), "{refused}");
    let missing = TicketEdit {
        at: None,
        ..title("second")
    };
    let refused = store.edit_ticket(id, &missing).unwrap_err().to_string();
    assert!(refused.contains("revision 2"), "{refused}");
    let ticket = store.ticket(id).unwrap();
    assert_eq!((ticket.title.as_str(), ticket.revision), ("first", 2));
    assert_eq!(store.events(id).unwrap().len(), 1);

    store.close_ticket(id).unwrap();
    assert!(matches!(
        store.edit_ticket(id, &edit(2, "surveyor")),
        Err(StoreError::Closed(_))
    ));
}

#[test]
fn an_edit_while_a_job_runs_needs_running_and_one_with_none_in_flight_does_not() {
    use crate::values::runner::{JobKind, JobState};
    let (store, _) = store();
    let id = ticket(&store, "base", &[]).id;
    let lease = Duration::from_secs(60);
    store.claim(id, "lane-a", lease).unwrap();
    // A live claim with no job in flight: the next job reads the new text.
    store.edit_ticket(id, &edit(1, "surveyor")).unwrap();

    let run = store.start_run(id, "mac").unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap();
    let refused = store.edit_ticket(id, &edit(2, "surveyor")).unwrap_err();
    let refused = refused.to_string();
    assert!(
        refused.contains(&format!("build job {}", job.id)),
        "{refused}"
    );
    assert!(refused.contains("--running"), "{refused}");
    assert_eq!(store.ticket(id).unwrap().revision, 2);

    let running = TicketEdit {
        running: true,
        ..edit(2, "surveyor")
    };
    assert_eq!(store.edit_ticket(id, &running).unwrap().0.revision, 3);

    store
        .finish_job(job.id, JobState::Succeeded, "log", None)
        .unwrap();
    assert_eq!(
        store
            .edit_ticket(id, &edit(3, "surveyor"))
            .unwrap()
            .0
            .revision,
        4
    );
    let questions = store.new_job(run, id, JobKind::Questions).unwrap();
    let (edited, event) = store.edit_ticket(id, &edit(4, "surveyor")).unwrap();
    assert_eq!(edited.revision, 5);
    assert_eq!(event.payload["questions_rerun"], true);
    let other = store.new_job(run, id, JobKind::Build).unwrap();
    assert!(
        store
            .edit_ticket(id, &edit(5, "surveyor"))
            .unwrap_err()
            .to_string()
            .contains("--running")
    );
    store
        .finish_job(other.id, JobState::Succeeded, "log", None)
        .unwrap();
    let running = TicketEdit {
        running: true,
        ..edit(5, "surveyor")
    };
    assert_eq!(store.edit_ticket(id, &running).unwrap().0.revision, 6);
    store
        .finish_job(questions.id, JobState::Succeeded, "log", None)
        .unwrap();
}

#[test]
fn a_close_request_records_the_event_and_drops_the_claim() {
    let (store, _) = store();
    let id = ticket(&store, "base", &[]).id;
    store.claim(id, "lane-a", Duration::from_secs(60)).unwrap();
    let payload = serde_json::json!({"reason": "duplicate of t-9", "by": "surveyor"});

    let row = store
        .request_close(id, "close.requested", &payload)
        .unwrap();
    assert_eq!(
        (row.name.as_str(), &row.payload),
        ("close.requested", &payload)
    );
    assert!(
        !store
            .renew_claim(id, "lane-a", Duration::from_secs(60))
            .unwrap()
    );
    assert_eq!(store.ticket(id).unwrap().state, TicketState::Open);

    store.close_ticket(id).unwrap();
    assert!(matches!(
        store.request_close(id, "close.requested", &payload),
        Err(StoreError::Closed(_))
    ));
    assert_eq!(store.events(id).unwrap().len(), 1);
}

fn ready_ids(store: &Store) -> Vec<TicketId> {
    store.ready_list().unwrap().iter().map(|t| t.id).collect()
}

fn urgent(store: &Store, id: TicketId) {
    store
        .set_priority(id, Priority::Urgent, "surveyor", Some("checks fail"))
        .unwrap();
}

#[test]
fn an_urgent_ticket_comes_before_older_normal_ones_and_low_after_them() {
    let (store, _) = store();
    let low = ticket(&store, "low", &[]).id;
    let old = ticket(&store, "old", &[]).id;
    let fix = ticket(&store, "fix", &[]).id;
    store
        .set_priority(low, Priority::Low, "flywheel", None)
        .unwrap();
    urgent(&store, fix);
    assert_eq!(ready_ids(&store), vec![fix, old, low]);
}

#[test]
fn urgent_tickets_start_in_the_order_they_were_marked_whatever_their_ids() {
    let (store, clock) = store();
    let first = ticket(&store, "first", &[]).id;
    let second = ticket(&store, "second", &[]).id;
    urgent(&store, second);
    clock.advance(Duration::from_secs(1));
    urgent(&store, first);
    assert_eq!(ready_ids(&store), vec![second, first]);

    // Marking it again keeps its time and replaces the reason only.
    clock.advance(Duration::from_secs(1));
    store
        .set_priority(second, Priority::Urgent, "flywheel", Some("still failing"))
        .unwrap();
    assert_eq!(ready_ids(&store), vec![second, first]);
    let again = store.ticket(second).unwrap();
    assert_eq!(again.priority_why.as_deref(), Some("still failing"));
    // Cleared and marked again, a new stretch starts.
    store
        .set_priority(second, Priority::Normal, "flywheel", None)
        .unwrap();
    assert_eq!(store.ticket(second).unwrap().priority_at, None);
    urgent(&store, second);
    assert_eq!(ready_ids(&store), vec![first, second]);
}

#[test]
fn a_blocker_of_an_urgent_ticket_reads_urgent_until_the_edge_or_the_ticket_goes() {
    let (store, clock) = store();
    let old = ticket(&store, "old", &[]).id;
    let deeper = ticket(&store, "deeper", &[]).id;
    let blocker = ticket(&store, "blocker", &[deeper]).id;
    let target = ticket(&store, "target", &[blocker]).id;
    urgent(&store, target);
    // Two edges away, `deeper` inherits too.
    assert_eq!(ready_ids(&store), vec![deeper, old]);
    let effective = store.effective_priority(deeper).unwrap();
    assert_eq!(effective.level, Priority::Urgent);
    assert_eq!(effective.from, Some(target));
    assert_eq!(
        effective.urgent_at,
        store.ticket(target).unwrap().priority_at
    );

    // A blocker marked urgent later than what it blocks takes the
    // earlier time, so it never sorts after the ticket it blocks.
    let other = ticket(&store, "other", &[]).id;
    clock.advance(Duration::from_secs(1));
    urgent(&store, other);
    clock.advance(Duration::from_secs(1));
    urgent(&store, deeper);
    assert_eq!(ready_ids(&store), vec![deeper, other, old]);
    assert_eq!(store.effective_priority(deeper).unwrap().from, Some(target));
    store
        .set_priority(deeper, Priority::Normal, "surveyor", None)
        .unwrap();
    store
        .set_priority(other, Priority::Normal, "surveyor", None)
        .unwrap();

    // With the edge gone it is normal again and sorts by id; the
    // blocker, now ready, still blocks the urgent ticket.
    store.unblock(blocker, deeper).unwrap();
    let effective = store.effective_priority(deeper).unwrap();
    assert_eq!((effective.level, effective.from), (Priority::Normal, None));
    assert_eq!(ready_ids(&store), vec![blocker, old, deeper, other]);
    store.block(blocker, deeper).unwrap();
    assert_eq!(ready_ids(&store), vec![deeper, old, other]);

    // Once the urgent ticket closes, its blockers are normal again.
    store.close_ticket(target).unwrap();
    assert_eq!(ready_ids(&store), vec![old, deeper, other]);
    assert_eq!(store.effective_priority(blocker).unwrap().from, None);
}

/// t-521, the incident: t-519 was closed with its date hold still on it,
/// and `ticket block t-520 --by t-519` returned `Ok` and recorded nothing.
/// It is refused, says why, and leaves no edge and no event.
#[test]
fn a_block_by_a_closed_ticket_is_refused_and_records_nothing() {
    let (store, _) = store();
    let blocker = ticket(&store, "blocker", &[]).id;
    let target = ticket(&store, "target", &[]).id;
    let until = Timestamp(store.now().0 + 86_400_000);
    store.hold(blocker, &Hold::Date { until }).unwrap();
    store.close_ticket(blocker).unwrap();

    let error = store.block(target, blocker).unwrap_err();

    let StoreError::Refused { reason, .. } = &error else {
        panic!("expected a refusal, got {error:?}");
    };
    assert!(reason.contains("is closed"), "{reason}");
    assert!(reason.contains(&blocker.to_string()), "{reason}");
    assert_eq!(edge_count(&store), 0);
    assert!(store.events(target).unwrap().is_empty());
}

/// The case the incident report described: both tickets open, the
/// blocker under a date hold. The block takes, shows in `open_blockers`,
/// takes the ticket off the ready list and writes one `ticket.blocked`
/// event; a repeat changes nothing, so it adds none.
#[test]
fn a_block_between_open_tickets_takes_and_writes_an_event() {
    let (store, _) = store();
    let blocker = ticket(&store, "blocker", &[]).id;
    let target = ticket(&store, "target", &[]).id;
    let until = Timestamp(store.now().0 + 86_400_000);
    store.hold(blocker, &Hold::Date { until }).unwrap();
    assert_eq!(ready_ids(&store), vec![target]);

    store.block(target, blocker).unwrap();
    store.block(target, blocker).unwrap();

    assert_eq!(store.open_blockers(target).unwrap(), vec![blocker]);
    assert_eq!(ready_ids(&store), Vec::<TicketId>::new());
    let events = store.events(target).unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].name, "ticket.blocked");
    assert_eq!(events[0].payload["blocker"], serde_json::json!(blocker));
}

fn edge_count(store: &Store) -> i64 {
    store
        .conn
        .query_row("SELECT COUNT(*) FROM deps", [], |row| row.get(0))
        .unwrap()
}

fn ready_in(store: &Store) -> Vec<TicketId> {
    let ready = store.ready_ordered().unwrap();
    ready.iter().map(|(ticket, _)| ticket.id).collect()
}

fn in_milestone(store: &Store, id: TicketId, milestone: &str) {
    store.set_milestone(id, Some(milestone)).unwrap();
}

/// Move `name` of `example/widgets` to place `to`.
fn rank(store: &Store, name: &str, to: i64) {
    store
        .rank_milestone(Some("example/widgets"), name, to, "surveyor", "order")
        .unwrap();
}

#[test]
fn the_earlier_ranked_milestone_starts_first_none_last_and_a_new_rank_applies_at_the_next_read() {
    let (store, _) = store();
    let none = ticket(&store, "no milestone", &[]).id;
    let third = ticket(&store, "v9", &[]).id;
    let later = ticket(&store, "later", &[]).id;
    let earlier = ticket(&store, "earlier", &[]).id;
    // Named first, v9 is ranked first until moved.
    in_milestone(&store, third, "v9");
    in_milestone(&store, later, "v2");
    in_milestone(&store, earlier, "v1");
    assert_eq!(ready_in(&store), vec![third, later, earlier, none]);
    rank(&store, "v1", 1);
    rank(&store, "v2", 2);
    assert_eq!(ready_in(&store), vec![earlier, later, third, none]);
    assert_eq!(ready_ids(&store), vec![earlier, later, third, none]);
}

#[test]
fn within_one_milestone_normal_starts_before_low() {
    let (store, _) = store();
    let low = ticket(&store, "low", &[]).id;
    let normal = ticket(&store, "normal", &[]).id;
    let elsewhere = ticket(&store, "normal in v2", &[]).id;
    in_milestone(&store, low, "v1");
    in_milestone(&store, normal, "v1");
    in_milestone(&store, elsewhere, "v2");
    store
        .set_priority(low, Priority::Low, "surveyor", Some("later"))
        .unwrap();
    // A low ticket in an earlier milestone still starts before a normal
    // one in a later.
    assert_eq!(ready_in(&store), vec![normal, low, elsewhere]);
}

#[test]
fn a_blocker_with_no_milestone_sorts_with_the_milestone_it_blocks() {
    let (store, _) = store();
    let other = ticket(&store, "other in v2", &[]).id;
    let deeper = ticket(&store, "deeper", &[]).id;
    let blocker = ticket(&store, "blocker", &[deeper]).id;
    let target = ticket(&store, "target in v1", &[blocker]).id;
    in_milestone(&store, other, "v2");
    in_milestone(&store, target, "v1");
    rank(&store, "v1", 1);
    // Two edges away, `deeper` takes v1 from `target`.
    assert_eq!(ready_in(&store), vec![deeper, other]);
    // A blocker in a later milestone takes the earlier one it blocks.
    in_milestone(&store, deeper, "v2");
    assert_eq!(ready_in(&store), vec![deeper, other]);
    // Once the edge goes, it sorts by its own.
    store.unblock(blocker, deeper).unwrap();
    assert_eq!(ready_in(&store), vec![blocker, other, deeper]);
}

#[test]
fn a_blocker_of_another_repo_sorts_with_the_milestone_it_blocks() {
    let (store, _) = store();
    let other = |title: &str| {
        let new = NewTicket {
            github_issue: None,
            repo: "example/gadgets".to_string(),
            title: title.to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        };
        store.new_ticket(&new).unwrap().id
    };
    let older = other("older, blocks nothing");
    let newer = other("newer, blocks a ticket in v1");
    let target = ticket(&store, "target in v1", &[]).id;
    in_milestone(&store, target, "v1");
    store.block(target, newer).unwrap();
    assert_eq!(ready_in(&store), vec![newer, older]);
}

#[test]
fn urgent_set_time_comes_before_the_milestone() {
    let (store, clock) = store();
    let marked_first = ticket(&store, "in v2", &[]).id;
    let marked_second = ticket(&store, "in v1", &[]).id;
    in_milestone(&store, marked_second, "v1");
    in_milestone(&store, marked_first, "v2");
    urgent(&store, marked_first);
    clock.advance(Duration::from_secs(1));
    urgent(&store, marked_second);
    assert_eq!(ready_in(&store), vec![marked_first, marked_second]);
}

#[test]
fn an_urgent_ticket_in_a_later_milestone_starts_before_a_normal_one_in_an_earlier() {
    let (store, _) = store();
    let first = ticket(&store, "first milestone", &[]).id;
    let fix = ticket(&store, "fix", &[]).id;
    let none = ticket(&store, "urgent, no milestone", &[]).id;
    in_milestone(&store, first, "v1");
    in_milestone(&store, fix, "v2");
    urgent(&store, fix);
    assert_eq!(ready_in(&store), vec![fix, first, none]);
    urgent(&store, none);
    assert_eq!(ready_in(&store), vec![fix, none, first]);
}

fn build_done(store: &Store, id: TicketId) {
    store
        .append_event(id, "build.done", &serde_json::json!({}))
        .unwrap();
}

#[test]
fn a_started_ticket_of_a_later_milestone_goes_before_an_unstarted_one_of_an_earlier() {
    let (store, _) = store();
    let fresh = ticket(&store, "fresh in v1", &[]).id;
    let started = ticket(&store, "started in v2", &[]).id;
    in_milestone(&store, fresh, "v1");
    in_milestone(&store, started, "v2");
    assert_eq!(ready_in(&store), vec![fresh, started]);
    build_done(&store, started);
    assert_eq!(store.started().unwrap(), BTreeSet::from([started]));
    assert_eq!(ready_in(&store), vec![started, fresh]);
}

#[test]
fn urgency_and_a_red_main_fix_still_go_before_a_started_ticket() {
    let (store, clock) = store();
    let started = ticket(&store, "started", &[]).id;
    let pressing = ticket(&store, "urgent", &[]).id;
    let fix = ticket(&store, "fix", &[]).id;
    build_done(&store, started);
    urgent(&store, pressing);
    assert_eq!(ready_in(&store), vec![pressing, started, fix]);

    // A fix for red main goes first, though it was marked later and
    // neither it nor the urgent one is started.
    store
        .record_main(&store.ticket(fix).unwrap().repo, true)
        .unwrap();
    clock.advance(Duration::from_secs(1));
    store
        .set_fixes_main(fix, true, "surveyor", Some("main fails"))
        .unwrap();
    assert_eq!(ready_in(&store), vec![fix, pressing, started]);
    let effective = store.effective_priority(fix).unwrap();
    assert_eq!(effective.level, Priority::Urgent);
    assert_eq!(
        effective.fixes_main_at,
        store.ticket(fix).unwrap().fixes_main_at
    );
    assert_eq!(effective.from, None);
    store
        .record_main(&store.ticket(fix).unwrap().repo, false)
        .unwrap();
    let effective = store.effective_priority(fix).unwrap();
    assert_eq!(
        (effective.level, effective.fixes_main_at),
        (Priority::Normal, None)
    );

    // A red release keeps the fix urgent even after main turns green.
    let repo = store.ticket(fix).unwrap().repo;
    let release = format!("release:{repo}");
    store.condition_open(&release, None).unwrap();
    let effective = store.effective_priority(fix).unwrap();
    assert_eq!(effective.level, Priority::Urgent);
    assert_eq!(
        effective.fixes_main_at,
        store.ticket(fix).unwrap().fixes_main_at
    );
    assert_eq!(effective.from, None);
    store.condition_close(&release).unwrap();
    assert_eq!(
        store.effective_priority(fix).unwrap().level,
        Priority::Normal
    );
}

#[test]
fn started_tickets_keep_milestone_order_then_id() {
    let (store, _) = store();
    let unstarted = ticket(&store, "unstarted in v1", &[]).id;
    let late = ticket(&store, "started in v2", &[]).id;
    let early = ticket(&store, "started in v1", &[]).id;
    let early_too = ticket(&store, "also started in v1", &[]).id;
    in_milestone(&store, unstarted, "v1");
    in_milestone(&store, late, "v2");
    in_milestone(&store, early, "v1");
    in_milestone(&store, early_too, "v1");
    for id in [early_too, late, early] {
        build_done(&store, id);
    }
    assert_eq!(ready_in(&store), vec![early, early_too, late, unstarted]);
}

#[test]
fn a_started_low_ticket_does_not_go_before_an_unstarted_normal_one_of_its_milestone() {
    let (store, _) = store();
    let normal = ticket(&store, "normal, unstarted", &[]).id;
    let low = ticket(&store, "low, started", &[]).id;
    for id in [normal, low] {
        in_milestone(&store, id, "v1");
    }
    store
        .set_priority(low, Priority::Low, "flywheel", None)
        .unwrap();
    build_done(&store, low);
    assert_eq!(ready_in(&store), vec![normal, low]);
}

/// Started first is the rule that lifts a built ticket over the
/// milestone (order.md, Amendment 2026-12-10 (2)); it cannot also be
/// held back by a `low` ticket of an earlier milestone, or the order
/// would loop: started normal, then unstarted normal of v1, then low of
/// v1, then started normal of v2 again.
#[test]
fn a_started_normal_ticket_goes_before_a_low_one_of_an_earlier_milestone() {
    let (store, _) = store();
    let low = ticket(&store, "low in v1", &[]).id;
    let started = ticket(&store, "started normal in v2", &[]).id;
    in_milestone(&store, low, "v1");
    in_milestone(&store, started, "v2");
    store
        .set_priority(low, Priority::Low, "flywheel", None)
        .unwrap();
    assert_eq!(ready_in(&store), vec![low, started]);
    build_done(&store, started);
    assert_eq!(ready_in(&store), vec![started, low]);
}

#[test]
fn a_why_is_checked_as_given_not_as_trimmed() {
    let (store, _) = store();
    let id = ticket(&store, "t", &[]).id;
    let long_then_space = format!("{} ", "x".repeat(PRIORITY_WHY_MAX));
    for why in [long_then_space.as_str(), "reason\n", "reason\n\n", "a\nb"] {
        assert!(
            matches!(
                store.set_priority(id, Priority::Urgent, "surveyor", Some(why)),
                Err(StoreError::Refused { .. })
            ),
            "{why:?}"
        );
    }
    let exact = "x".repeat(PRIORITY_WHY_MAX);
    store
        .set_priority(id, Priority::Urgent, "surveyor", Some(&exact))
        .unwrap();
}

#[test]
fn a_closed_ticket_takes_a_priority_change() {
    let (store, _) = store();
    let id = ticket(&store, "done", &[]).id;
    store.close_ticket(id).unwrap();
    store
        .set_priority(id, Priority::Low, "surveyor", None)
        .unwrap();
    assert_eq!(store.ticket(id).unwrap().priority, Priority::Low);
}

#[test]
fn the_ready_list_leaves_out_blocked_and_closed_tickets() {
    let (store, _) = store();
    let base = ticket(&store, "base", &[]);
    let other = ticket(&store, "other", &[]);
    let blocked = ticket(&store, "blocked", &[base.id, other.id]);
    let ids = |tickets: Vec<Ticket>| tickets.iter().map(|t| t.id).collect::<Vec<_>>();

    assert_eq!(ids(store.ready_list().unwrap()), vec![base.id, other.id]);
    assert_eq!(
        store.open_blockers(blocked.id).unwrap(),
        vec![base.id, other.id]
    );

    assert_eq!(store.close_ticket(base.id).unwrap(), Vec::new());
    assert_eq!(ids(store.ready_list().unwrap()), vec![other.id]);

    assert_eq!(store.close_ticket(other.id).unwrap(), vec![blocked.id]);
    assert_eq!(ids(store.ready_list().unwrap()), vec![blocked.id]);
    assert_eq!(store.close_ticket(other.id).unwrap(), vec![blocked.id]);
}

#[test]
fn a_held_ticket_is_off_the_ready_list_and_a_date_hold_ends_by_itself() {
    let (store, clock) = store();
    let id = ticket(&store, "held", &[]).id;
    let ready = |store: &Store| store.ready_list().unwrap().len();
    let until = Timestamp(store.now().0 + 60_000);

    store.hold(id, &Hold::Date { until }).unwrap();
    // A second date replaces the first.
    let later = Timestamp(until.0 + 60_000);
    store.hold(id, &Hold::Date { until: later }).unwrap();
    store.hold(id, &Hold::Sighting).unwrap();
    for issue in [12, 7, 12] {
        let issue = IssueNumber(issue);
        store.hold(id, &Hold::Issue { issue }).unwrap();
    }
    let issue = |n| Hold::Issue {
        issue: IssueNumber(n),
    };
    assert_eq!(
        store.holds(id).unwrap(),
        vec![
            Hold::Date { until: later },
            Hold::Sighting,
            issue(7),
            issue(12)
        ]
    );
    assert_eq!(ready(&store), 0);

    store.clear_hold(id, Some(&Hold::Sighting)).unwrap();
    store.clear_hold(id, Some(&issue(7))).unwrap();
    assert_eq!(
        store.holds(id).unwrap(),
        vec![Hold::Date { until: later }, issue(12)]
    );
    store.clear_hold(id, Some(&issue(12))).unwrap();
    assert_eq!(ready(&store), 0);

    // The date hold ends when the clock reaches it: no one acts.
    clock.advance(Duration::from_secs(119));
    assert_eq!(ready(&store), 0);
    clock.advance(Duration::from_secs(1));
    assert_eq!(store.holds(id).unwrap(), Vec::new());
    assert_eq!(ready(&store), 1);

    // Clearing with no kind removes every hold.
    store.hold(id, &Hold::Sighting).unwrap();
    store.hold(id, &issue(3)).unwrap();
    store.clear_hold(id, None).unwrap();
    assert_eq!(store.holds(id).unwrap(), Vec::new());
    assert_eq!(ready(&store), 1);

    store.close_ticket(id).unwrap();
    assert!(matches!(
        store.hold(id, &Hold::Sighting),
        Err(StoreError::Closed(_))
    ));
}

#[test]
fn a_held_ticket_cannot_be_claimed_except_to_close_it_and_a_claimed_one_cannot_be_held() {
    let (store, _) = store();
    let id = ticket(&store, "a", &[]).id;
    let lease = std::time::Duration::from_secs(60);
    store.hold(id, &Hold::Sighting).unwrap();
    assert!(matches!(
        store.claim(id, "lane-a", lease),
        Err(StoreError::Held(held)) if held == id
    ));
    assert!(!store.is_claimed(id).unwrap());
    // The close path goes past a hold.
    store.claim_for_close(id, "lane-a", lease).unwrap();
    store.release_claim(id, "lane-a").unwrap();
    store.clear_hold(id, None).unwrap();
    store.claim(id, "lane-a", lease).unwrap();
    // The hold is refused in its own transaction while the claim lives.
    assert!(matches!(
        store.hold(id, &Hold::Sighting),
        Err(StoreError::AlreadyClaimed { .. })
    ));
    assert_eq!(store.holds(id).unwrap(), Vec::new());
}

#[test]
fn a_parked_claimed_ticket_can_be_held_only_after_its_job_ends() {
    use crate::values::runner::{JobKind, JobState};
    let (store, _) = store();
    let id = ticket(&store, "flake", &[]).id;
    store.claim(id, "lane", Duration::from_secs(60)).unwrap();
    let run = store.start_run(id, "worker").unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap();
    store
        .append_event(
            id,
            "parked",
            &serde_json::json!({"step":"build", "reason":"job_failed", "seen":"failed", "logs":[]}),
        )
        .unwrap();
    assert!(store.parked(id).unwrap());
    assert!(store.hold(id, &Hold::Sighting).is_err());
    assert!(store.parked(id).unwrap());
    assert!(!store.is_held(id).unwrap());
    store
        .finish_job(job.id, JobState::Failed, "", None)
        .unwrap();
    let external = super::NewExternalHold {
        repo: "example/other".into(),
        number: IssueNumber(1),
        url: "https://github.com/example/other/issues/1".into(),
        state: crate::values::github::ExternalState::Open,
        checked_at: store.now(),
        comment: None,
    };
    store
        .hold_with_external(id, &[Hold::Sighting], std::slice::from_ref(&external), None)
        .unwrap();
    assert!(store.external_holdable(id).is_ok());
    assert_eq!(store.external_holds(id).unwrap().len(), 1);
    assert!(store.is_claimed(id).unwrap());
    assert!(store.is_held(id).unwrap());
    assert!(!store.parked(id).unwrap());
    assert!(store.parks().unwrap().iter().all(|park| park.ticket != id));
    // The claim outlives the park, so a second hold and a replacement must
    // still work, as they do when a command names more than one hold.
    let issue = Hold::Issue {
        issue: IssueNumber(12),
    };
    let until = Timestamp(store.now().0 + 60_000);
    let later = Timestamp(store.now().0 + 120_000);
    store.hold(id, &issue).unwrap();
    store.hold(id, &Hold::Date { until }).unwrap();
    store.hold(id, &Hold::Date { until: later }).unwrap();
    store.hold(id, &Hold::Sighting).unwrap();
    assert_eq!(
        store.holds(id).unwrap(),
        vec![Hold::Date { until: later }, Hold::Sighting, issue]
    );
    let running = store.new_job(run, id, JobKind::Build).unwrap();
    assert!(matches!(
        store.hold(id, &Hold::Sighting),
        Err(StoreError::AlreadyClaimed { .. })
    ));
    assert!(matches!(
        store.external_holdable(id),
        Err(StoreError::AlreadyClaimed { .. })
    ));
    store
        .finish_job(running.id, JobState::Failed, "", None)
        .unwrap();
    store.release_claim(id, "lane").unwrap();
    assert!(matches!(
        store.claim(id, "lane", Duration::from_secs(60)),
        Err(StoreError::Held(_))
    ));
    store.clear_hold(id, Some(&Hold::Sighting)).unwrap();
    assert!(matches!(
        store.claim(id, "lane", Duration::from_secs(60)),
        Err(StoreError::Held(_))
    ));
    store.clear_hold(id, None).unwrap();
    store.claim(id, "lane", Duration::from_secs(60)).unwrap();
}

#[test]
fn labels_and_milestone_are_set_and_filter_the_list_by_exact_match() {
    let (store, _) = store();
    let moved = Moved {
        labels: vec!["bug".to_string(), "area:tui".to_string(), "bug".to_string()],
        milestone: Some("v0.0.1".to_string()),
        branch: Some("fix/thing".to_string()),
        rounds_before: 3,
        diagnose_first: true,
        imported_label: Some("status:ready".to_string()),
        outside: true,
    };
    let a = store
        .new_ticket_moved(&new_ticket("a", &[]), &moved)
        .unwrap();
    assert_eq!(a.labels, ["area:tui", "bug"]);
    assert_eq!(a.milestone.as_deref(), Some("v0.0.1"));
    assert_eq!(a.branch.as_deref(), Some("fix/thing"));
    assert_eq!(a.rounds_before, 3);
    assert!(a.diagnose_first);
    assert_eq!(a.imported_label.as_deref(), Some("status:ready"));
    assert!(a.outside);
    assert_eq!(store.ticket(a.id).unwrap(), a);
    let b = ticket(&store, "b", &[]).id;
    assert_eq!(store.ticket(b).unwrap().labels, Vec::<String>::new());

    store.label(b, "area:tui", false).unwrap();
    store.label(b, "area:tui", false).unwrap();
    store.label(a.id, "bug", true).unwrap();
    assert_eq!(store.ticket(a.id).unwrap().labels, ["area:tui"]);

    let ids = |labels: &[&str], milestone: Option<&str>| {
        let labels: Vec<String> = labels.iter().map(|l| l.to_string()).collect();
        let found = store.list_tickets_where(&labels, milestone).unwrap();
        found.iter().map(|t| t.id).collect::<Vec<_>>()
    };
    assert_eq!(ids(&["area:tui"], None), vec![a.id, b]);
    assert_eq!(ids(&["area:*"], None), Vec::new());
    assert_eq!(ids(&["area:tui"], Some("v0.0.1")), vec![a.id]);
    store.label(b, "docs", false).unwrap();
    assert_eq!(ids(&["area:tui", "docs"], None), vec![b]);

    store.set_milestone(b, Some("v0.0.1")).unwrap();
    store.set_milestone(a.id, None).unwrap();
    assert_eq!(ids(&[], Some("v0.0.1")), vec![b]);
    assert_eq!(store.ticket(a.id).unwrap().milestone, None);
}

#[test]
fn marks_set_in_one_millisecond_keep_the_order_they_were_set_in() {
    let (store, _) = crate::store::testing::store();
    let [a, b, c] = ["a", "b", "c"].map(|title| ticket(&store, title, &[]).id);
    store
        .record_main(&store.ticket(a).unwrap().repo, true)
        .unwrap();
    // The clock never moves: every mark has the same wall time.
    for id in [c, a, b] {
        store
            .set_fixes_main(id, true, "surveyor", Some("x"))
            .unwrap();
    }
    let order: Vec<TicketId> = store
        .ready_ordered()
        .unwrap()
        .into_iter()
        .map(|(ticket, _)| ticket.id)
        .collect();
    assert_eq!(order, [c, a, b]);
}

#[test]
fn a_merge_under_the_mark_waits_for_an_earlier_marked_ticket_of_the_repo() {
    let (store, clock) = crate::store::testing::store();
    let [first, second] = ["first", "second"].map(|title| ticket(&store, title, &[]).id);
    store
        .set_fixes_main(first, true, "surveyor", Some("one"))
        .unwrap();
    clock.advance(Duration::from_secs(1));
    store
        .set_fixes_main(second, true, "flywheel", Some("two"))
        .unwrap();
    // The later mark merges nothing while the earlier one is open; a
    // start is not ordered this way.
    assert!(store.record_hold_passed(second, "merge").unwrap().is_none());
    assert!(store.record_hold_passed(second, "start").unwrap().is_some());
    assert!(store.record_hold_passed(first, "merge").unwrap().is_some());
    store.close_ticket(first).unwrap();
    assert!(store.record_hold_passed(second, "merge").unwrap().is_some());
}

#[test]
fn a_merge_is_recorded_once_and_a_cleared_mark_passes_nothing() {
    let (mut store, _) = crate::store::testing::store();
    let id = ticket(&store, "fix", &[]).id;
    let steps = |store: &Store| {
        let events = store.events(id).unwrap();
        events
            .iter()
            .filter(|e| e.name == "main.hold_passed")
            .count()
    };
    store
        .set_fixes_main(id, true, "surveyor", Some("x"))
        .unwrap();
    let first = store.record_hold_passed(id, "merge").unwrap().unwrap();
    for _ in 0..100 {
        store
            .append_event(id, "padding", &serde_json::json!({}))
            .unwrap();
    }
    let operation = crate::store::testing::count_operation(&mut store);
    let again = store.record_hold_passed(id, "merge").unwrap().unwrap();
    assert!(operation.taken().event_rows <= 2);
    drop(operation);
    assert_eq!(first.seq, again.seq);
    assert_eq!(steps(&store), 1);
    // Cleared a moment before the merge: nothing passes, nothing is
    // written, so the report never names a marker that is gone.
    store.set_fixes_main(id, false, "surveyor", None).unwrap();
    assert!(store.record_hold_passed(id, "merge").unwrap().is_none());
    assert_eq!(steps(&store), 1);
}

/// P-9450: a Done page costs what it returns: ten times the closed
/// tickets behind it add no statements and (almost) no SQL steps.
#[test]
fn a_closed_page_costs_the_same_with_ten_times_the_closed_tickets() {
    let work = |closed: usize| {
        let (mut store, clock) = store();
        for n in 0..closed {
            let id = ticket(&store, &format!("t{n}"), &[]).id;
            store
                .append_event(
                    id,
                    "after_merge.done",
                    &serde_json::json!({"unblocked": []}),
                )
                .unwrap();
            store.close_ticket(id).unwrap();
            clock.advance(Duration::from_secs(1));
        }
        let oldest = store.closed_page(None, None, closed).unwrap().unwrap();
        let oldest = oldest.last().unwrap().id;
        let counted = crate::store::testing::count_work(&mut store);
        let page = store.closed_page(None, None, 50).unwrap().unwrap();
        let next = store
            .closed_page(Some(page[49].id), None, 50)
            .unwrap()
            .unwrap();
        assert_eq!((page.len(), next.len()), (50, 50));
        // The end of the list: the oldest closed ticket has nothing after it,
        // and that empty page costs no more than a full one.
        let end = store.closed_page(Some(oldest), None, 50).unwrap().unwrap();
        assert!(end.is_empty());
        counted.taken()
    };
    let (small, big) = (work(100), work(1000));
    assert!(big.0 * 5 <= small.0 * 6, "{small:?} statements, {big:?}");
    // Thousands of steps: the 10x store adds no more than 20%.
    assert!(big.1 * 5 <= small.1.max(1) * 6, "{small:?} steps, {big:?}");
}
#[test]
fn stamped_cursor_keeps_all_unstamped_tickets_after_it() {
    let (store, clock) = store();
    for n in 0..52 {
        let id = ticket(&store, &format!("stamped {n}"), &[]).id;
        store
            .append_event(
                id,
                "after_merge.done",
                &serde_json::json!({"unblocked": []}),
            )
            .unwrap();
        store.close_ticket(id).unwrap();
        clock.advance(Duration::from_secs(1));
    }
    let unstamped = ticket(&store, "unstamped", &[]).id;
    store.close_ticket(unstamped).unwrap();
    let page = store.closed_page(None, None, 50).unwrap().unwrap();
    let next = store
        .closed_page(Some(page[49].id), None, 50)
        .unwrap()
        .unwrap();
    assert_eq!(next.len(), 3);
    assert_eq!(next.last().unwrap().id, unstamped);
}

/// The dispatcher asks both many times a tick, so they cost what the asked
/// events are, not the open tickets' whole records (t-1748).
#[test]
fn asking_which_tickets_close_or_are_started_reads_no_ticket_record() {
    let (mut store, _) = store();
    let work = crate::store::testing::count_work(&mut store);
    let [plain, closing, stopped, built] =
        ["plain", "closing", "stopped", "built"].map(|title| ticket(&store, title, &[]).id);
    let event = |id, name: &str, payload| store.append_event(id, name, &payload).unwrap();
    event(closing, "close.requested", serde_json::json!({}));
    event(stopped, "close.requested", serde_json::json!({}));
    event(built, "build.done", serde_json::json!({}));
    store
        .conn
        .execute(
            "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x + 1 FROM n WHERE x < 1999),
         ids(id) AS (VALUES (?1), (?2), (?3), (?4))
         INSERT INTO events (ticket_id, name, payload, at)
         SELECT id, 'other', json_object('n', x), ?5 FROM n CROSS JOIN ids",
            rusqlite::params![plain.0, closing.0, stopped.0, built.0, store.now().0],
        )
        .unwrap();
    event(closing, "parked", serde_json::json!({ "step": "build" }));
    event(
        stopped,
        "parked",
        serde_json::json!({ "reason": "stopped" }),
    );
    let before = work.taken().1;
    let closes = store.close_requested().unwrap();
    let started = store.started().unwrap();
    let steps = work.taken().1 - before;
    assert_eq!(closes, [closing]);
    assert_eq!(started.into_iter().collect::<Vec<_>>(), [built]);
    assert!(steps <= 2, "{steps}k steps for 8,000 events of no interest");
}

/// `hold_why` records the reason, trimmed, with the start hold it names; a
/// blank reason records none.
#[test]
fn start_hold_keeps_its_reason() {
    let (store, _) = store();
    let id = ticket(&store, "waiting", &[]).id;
    store
        .hold_why(id, &Hold::Sighting, Some("  waiting on a sighting "))
        .unwrap();
    let why = |store: &Store| -> Option<String> {
        store
            .conn
            .query_row(
                "SELECT why FROM holds WHERE ticket_id = ?1 AND kind = 'sighting'",
                [id.0],
                |row| row.get(0),
            )
            .unwrap()
    };
    assert_eq!(why(&store).as_deref(), Some("waiting on a sighting"));
    store.hold_why(id, &Hold::Sighting, Some("  ")).unwrap();
    assert_eq!(why(&store), None);
}
