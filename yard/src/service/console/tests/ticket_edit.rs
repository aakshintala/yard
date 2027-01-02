//! Ticket read facts and owner text edits through the console.

use super::passkey::{enrolled_with, request, send_with};
use super::threads::{ok, pressed, write};
use super::tickets::{json_of, ticket};
use super::*;
use crate::store::Hold;
use crate::types::Timestamp;

fn activity_count(world: &World, id: TicketId, action: &str) -> usize {
    let text = format!("{id} {action} by owner");
    json_of(world, "/api/activity")["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["text"] == text)
        .count()
}

#[test]
fn owner_edits_with_revision_and_noops_without_an_event() {
    let (world, phone) = enrolled_with("ticket-edit", true);
    let id = ticket(&world, "o/r", "Before", "Old body", None);
    world
        .store
        .hold(
            id,
            &Hold::Date {
                until: Timestamp(2_000_000_000_000),
            },
        )
        .unwrap();
    world.store.hold(id, &Hold::Sighting).unwrap();
    world.store.label(id, "blue", false).unwrap();
    world.store.label(id, "amber", false).unwrap();
    let elsewhere = ticket(&world, "o/elsewhere", "Elsewhere", "", None);
    world.store.label(elsewhere, "foreign", false).unwrap();
    world
        .store
        .set_milestone(elsewhere, Some("Foreign"))
        .unwrap();
    let other = ticket(&world, "o/r", "Other", "", None);
    world.store.label(other, "blue", false).unwrap();
    world.store.label(other, "temporary", false).unwrap();
    world.store.label(other, "temporary", true).unwrap();
    world.store.label(other, "blue", true).unwrap();
    world.store.set_milestone(id, Some("Zulu")).unwrap();
    world.store.set_milestone(other, Some("Alpha")).unwrap();
    let path = format!("/api/tickets/{id}");
    let read = json_of(&world, &path);
    assert_eq!(read["body"], "Old body");
    assert_eq!(read["hold"]["kind"], "date");
    assert_eq!(read["holds"].as_array().unwrap().len(), 2);
    assert_eq!(read["holds"][1]["kind"], "sighting");
    assert_eq!(read["repo_labels"], json!(["amber", "blue"]));
    assert_eq!(read["repo_milestones"], json!(["Zulu", "Alpha"]));
    let edit = format!("{path}/edit");
    let no_session = request(
        world.addr,
        None,
        "POST",
        &edit,
        r#"{"at":1,"title":"X"}"#,
        None,
    );
    assert_ne!(status(&no_session), "200");
    let before = world.store.events(id).unwrap().len();
    let (status, invalid) = write(
        &world,
        &phone,
        &edit,
        &json!({"at":1,"title":"x".repeat(81)}),
    );
    assert_eq!(status, "400");
    assert_eq!(invalid["error"], "title");
    assert_eq!(world.store.events(id).unwrap().len(), before);
    let result = ok(
        &world,
        &phone,
        &edit,
        json!({"at":1,"title":"After","body":"New body"}),
    );
    assert_eq!(result["revision"], 2);
    assert!(
        result["text"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && !s.contains('\n'))
    );
    let events = world.store.events(id).unwrap();
    assert_eq!(events.len(), before + 1);
    assert_eq!(events.last().unwrap().payload["by"], "owner");
    let activity = json_of(&world, "/api/activity");
    assert!(
        activity
            .to_string()
            .contains(&format!("{id} edited by owner"))
    );
    let run = world.store.start_run(id, "mac").unwrap();
    world
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    let (status, confirm) = write(&world, &phone, &edit, &json!({"at":2,"body":"Later"}));
    assert_eq!(status, "409");
    assert_eq!(confirm["error"], "confirm");
    assert!(confirm["detail"].to_string().contains("old text"));
    let running = ok(
        &world,
        &phone,
        &edit,
        json!({"at":2,"body":"Later","running":true}),
    );
    assert_eq!(running["revision"], 3);
    assert!(
        running["text"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && !s.contains('\n'))
    );
    let (status, stale) = write(&world, &phone, &edit, &json!({"at":1,"title":"Lost"}));
    assert_eq!(status, "409");
    assert_eq!(stale["error"], "stale");
    assert_eq!(stale["revision"], 3);
    assert_eq!(stale["title"], "After");
    assert_eq!(stale["body"], "Later");
    let count = world.store.events(id).unwrap().len();
    let no_op = ok(&world, &phone, &edit, json!({"at":3,"title":"After"}));
    assert_eq!(no_op["revision"], 3);
    assert!(
        no_op["text"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && !s.contains('\n'))
    );
    assert_eq!(world.store.events(id).unwrap().len(), count);
    assert_eq!(activity_count(&world, id, "edited"), 2);
    world.store.close_ticket(id).unwrap();
    let (status, closed) = write(&world, &phone, &edit, &json!({"at":3,"title":"No"}));
    assert_eq!(status, "409");
    assert_eq!(closed["error"], "closed");
}

#[test]
fn owner_edits_during_questions_without_confirming_old_text() {
    let (world, phone) = enrolled_with("ticket-edit-questions", true);
    let id = ticket(&world, "o/r", "Before", "Old", None);
    let run = world.store.start_run(id, "test").unwrap();
    world
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Questions)
        .unwrap();
    let result = ok(
        &world,
        &phone,
        &format!("/api/tickets/{id}/edit"),
        json!({"at":1,"body":"New"}),
    );
    assert_eq!(result["revision"], 2);
    assert!(
        result["text"]
            .as_str()
            .unwrap()
            .contains("questions step will read the new text")
    );
}

#[test]
fn owner_changes_ticket_fields_atomically_and_closed_tickets_refuse() {
    let (world, phone) = enrolled_with("ticket-fields", false);
    let id = ticket(&world, "example/widgets", "A", "", None);
    let other = ticket(&world, "example/widgets", "B", "", None);
    world.store.set_milestone(other, Some("Release")).unwrap();
    let path = |part: &str| format!("/api/tickets/{id}/{part}");
    for (part, body) in [
        ("priority", json!({"level":"low"})),
        ("milestone", json!({"milestone":"Release"})),
        ("labels", json!({"add":["bug"]})),
        ("hold", json!({"until":"2027-01-01"})),
        ("close", json!({"reason":"abandoned"})),
    ] {
        let answer = request(
            world.addr,
            None,
            "POST",
            &path(part),
            &body.to_string(),
            None,
        );
        assert_eq!(status(&answer), "401", "{part}");
    }
    let (code, _) = write(
        &world,
        &phone,
        &path("priority"),
        &json!({"level":"urgent"}),
    );
    assert_eq!(code, "400");
    ok(
        &world,
        &phone,
        &path("priority"),
        json!({"level":"urgent", "why":"needed now"}),
    );
    let before = world.store.events(id).unwrap().len();
    ok(
        &world,
        &phone,
        &path("priority"),
        json!({"level":"urgent", "why":"needed now"}),
    );
    assert_eq!(world.store.events(id).unwrap().len(), before);
    assert_eq!(
        world.store.ticket(id).unwrap().priority_by.as_deref(),
        Some("owner")
    );
    let (code, _) = write(
        &world,
        &phone,
        &path("milestone"),
        &json!({"milestone":"Typo"}),
    );
    assert_eq!(code, "400");
    assert!(
        !world
            .store
            .milestone_names("example/widgets")
            .unwrap()
            .contains(&"Typo".to_string())
    );
    ok(
        &world,
        &phone,
        &path("milestone"),
        json!({"milestone":"Release"}),
    );
    let before = world.store.events(id).unwrap().len();
    ok(
        &world,
        &phone,
        &path("milestone"),
        json!({"milestone":"Release"}),
    );
    assert_eq!(world.store.events(id).unwrap().len(), before);
    ok(
        &world,
        &phone,
        &path("milestone"),
        json!({"milestone":null}),
    );
    assert_eq!(world.store.ticket(id).unwrap().milestone, None);
    let before = world.store.events(id).unwrap().len();
    ok(
        &world,
        &phone,
        &path("milestone"),
        json!({"milestone":null}),
    );
    assert_eq!(world.store.events(id).unwrap().len(), before);
    let (code, _) = write(
        &world,
        &phone,
        &path("labels"),
        &json!({"add":["bug", " "]}),
    );
    assert_eq!(code, "400");
    assert!(world.store.ticket(id).unwrap().labels.is_empty());
    ok(
        &world,
        &phone,
        &path("labels"),
        json!({"add":["bug", "ui"]}),
    );
    let before = world.store.events(id).unwrap().len();
    ok(&world, &phone, &path("labels"), json!({"add":["bug"]}));
    assert_eq!(world.store.events(id).unwrap().len(), before);
    ok(
        &world,
        &phone,
        &path("labels"),
        json!({"add":["new"], "remove":["ui"]}),
    );
    assert_eq!(world.store.ticket(id).unwrap().labels, vec!["bug", "new"]);
    assert_eq!(world.store.events(id).unwrap().len(), before + 1);
    ok(&world, &phone, &path("labels"), json!({"remove":["bug"]}));
    assert_eq!(world.store.ticket(id).unwrap().labels, vec!["new"]);
    let activity = json_of(&world, "/api/activity");
    assert!(
        activity
            .to_string()
            .contains(&format!("{id} labels changed by owner"))
    );
    assert_eq!(activity_count(&world, id, "priority changed"), 1);
    assert_eq!(activity_count(&world, id, "milestone changed"), 2);
    assert_eq!(activity_count(&world, id, "labels changed"), 3);
    world.store.close_ticket(id).unwrap();
    for (part, body) in [
        ("priority", json!({"level":"low"})),
        ("milestone", json!({"milestone":null})),
        ("labels", json!({"add":["bug"]})),
    ] {
        let (code, value) = write(&world, &phone, &path(part), &body);
        assert_eq!(
            (code.as_str(), value["error"].as_str()),
            ("409", Some("closed"))
        );
    }
}

#[test]
fn clearing_holds_confirms_reasons_and_notifies_the_right_roles() {
    let (world, phone) = enrolled_with("ticket-holds", false);
    let id = ticket(&world, "example/widgets", "A", "", None);
    let path = format!("/api/tickets/{id}/hold");
    let body = json!({"clear":true});
    let (code, value) = write(&world, &phone, &path, &body);
    assert_eq!(code, "401", "{value}");
    for why in [Some("migration"), None] {
        world.store.hold_why(id, &Hold::Sighting, why).unwrap();
        let (code, value) = pressed(&world, &phone, &path, &body.to_string());
        assert_eq!(code, "409", "{value}");
        assert_eq!(value["error"], "confirm");
        assert!(
            value["detail"]
                .to_string()
                .contains(why.unwrap_or("No reason was recorded"))
        );
        let before = world.store.posts_after(0).unwrap().len();
        let (code, value) = pressed(
            &world,
            &phone,
            &path,
            &json!({"clear":true,"confirm":true}).to_string(),
        );
        assert_eq!(code, "200", "{value}");
        let posts = world.store.posts_after(0).unwrap();
        assert_eq!(posts.len(), before + 1);
        assert_eq!(posts.last().unwrap().addressee, "flywheel");
        assert!(posts.last().unwrap().body.contains(&id.to_string()));
    }
    world
        .store
        .set_merge_hold(id, true, "surveyor", Some("migration guard"))
        .unwrap();
    world
        .store
        .hold_why(
            id,
            &Hold::Date {
                until: Timestamp(2_000_000_000_000),
            },
            Some("start guard"),
        )
        .unwrap();
    let (code, value) = pressed(&world, &phone, &path, &body.to_string());
    assert_eq!(code, "409");
    assert!(value["detail"].to_string().contains("start guard"));
    assert!(!value["detail"].to_string().contains("migration guard"));
    let (code, value) = pressed(
        &world,
        &phone,
        &path,
        &json!({"clear":true,"confirm":true}).to_string(),
    );
    assert_eq!(code, "200", "{value}");
    assert!(world.store.merge_hold(id).unwrap().is_some());
    let merge_clear = json!({"clear":true,"merge_only":true});
    let (code, value) = pressed(&world, &phone, &path, &merge_clear.to_string());
    assert_eq!(code, "409");
    assert!(value["detail"].to_string().contains("migration guard"));
    let before = world.store.posts_after(0).unwrap().len();
    let (code, value) = pressed(
        &world,
        &phone,
        &path,
        &json!({"clear":true,"merge_only":true,"confirm":true}).to_string(),
    );
    assert_eq!(code, "200", "{value}");
    let posts = world.store.posts_after(0).unwrap();
    assert_eq!(posts.len(), before + 1);
    assert_eq!(posts.last().unwrap().addressee, "surveyor");
    let (code, value) = pressed(
        &world,
        &phone,
        &path,
        &json!({"until":"2027-01-01"}).to_string(),
    );
    assert_eq!(code, "200", "{value}");
    let before = world.store.events(id).unwrap().len();
    let (code, value) = pressed(
        &world,
        &phone,
        &path,
        &json!({"until":"2027-01-01"}).to_string(),
    );
    assert_eq!(code, "200", "{value}");
    assert_eq!(world.store.events(id).unwrap().len(), before);
    assert_eq!(activity_count(&world, id, "hold cleared"), 3);
    assert_eq!(activity_count(&world, id, "merge hold changed"), 1);
    assert_eq!(activity_count(&world, id, "hold set"), 1);
    world.store.close_ticket(id).unwrap();
    let (code, value) = pressed(&world, &phone, &path, &body.to_string());
    assert_eq!(
        (code.as_str(), value["error"].as_str()),
        ("409", Some("closed"))
    );
}

#[test]
fn clearing_external_holds_requires_confirmation_and_keeps_merge_hold() {
    use crate::ports::github::ExternalState;
    use crate::store::NewExternalHold;
    use crate::types::IssueNumber;

    let (world, phone) = enrolled_with("ticket-external-clear", false);
    for with_start in [false, true] {
        let id = ticket(&world, "example/widgets", "A", "", None);
        let external = NewExternalHold {
            repo: "other/tool".into(),
            number: IssueNumber(7),
            url: "https://github.com/other/tool/issues/7".into(),
            state: ExternalState::Open,
            checked_at: Timestamp(1_796_000_000_000),
            comment: None,
        };
        let starts = if with_start {
            vec![Hold::Sighting]
        } else {
            vec![]
        };
        world
            .store
            .hold_with_external(id, &starts, &[external], Some("upstream fix"))
            .unwrap();
        world
            .store
            .set_merge_hold(id, true, "surveyor", Some("merge guard"))
            .unwrap();
        let path = format!("/api/tickets/{id}/hold");
        let (code, value) = pressed(&world, &phone, &path, &json!({"clear":true}).to_string());
        assert_eq!(code, "409", "{value}");
        assert!(value["detail"].to_string().contains("other/tool#7"));
        assert!(value["detail"].to_string().contains("upstream fix"));
        assert_eq!(world.store.external_holds(id).unwrap().len(), 1);
        let before = world.store.posts_after(0).unwrap().len();
        let (code, value) = pressed(
            &world,
            &phone,
            &path,
            &json!({"clear":true,"confirm":true}).to_string(),
        );
        assert_eq!(code, "200", "{value}");
        assert!(world.store.external_holds(id).unwrap().is_empty());
        assert!(world.store.holds(id).unwrap().is_empty());
        assert!(world.store.merge_hold(id).unwrap().is_some());
        let posts = world.store.posts_after(0).unwrap();
        assert_eq!(posts.len(), before + 1);
        assert_eq!(posts.last().unwrap().addressee, "flywheel");
    }
}

#[test]
fn confirmed_clear_without_a_recipient_still_clears_the_hold() {
    let (world, phone) = enrolled_with("ticket-removed-hold-recipient", false);
    let id = ticket(&world, "removed/repo", "A", "", None);
    let path = format!("/api/tickets/{id}/hold");
    world
        .store
        .hold_why(id, &Hold::Sighting, Some("guard"))
        .unwrap();
    let before = world.store.posts_after(0).unwrap().len();
    let (code, _) = pressed(&world, &phone, &path, &json!({"clear":true}).to_string());
    assert_eq!(code, "409");
    let (code, value) = pressed(
        &world,
        &phone,
        &path,
        &json!({"clear":true,"confirm":true}).to_string(),
    );
    assert_eq!(code, "200", "{value}");
    assert!(world.store.holds(id).unwrap().is_empty());
    world
        .store
        .set_merge_hold(id, true, "departed", Some("guard"))
        .unwrap();
    world
        .store
        .record_role_removed("departed", "owner", &[], &[])
        .unwrap();
    let (code, _) = pressed(
        &world,
        &phone,
        &path,
        &json!({"merge_only":true,"clear":true}).to_string(),
    );
    assert_eq!(code, "409");
    let (code, value) = pressed(
        &world,
        &phone,
        &path,
        &json!({"merge_only":true,"clear":true,"confirm":true}).to_string(),
    );
    assert_eq!(code, "200", "{value}");
    assert!(world.store.merge_hold(id).unwrap().is_none());
    assert_eq!(world.store.posts_after(0).unwrap().len(), before);
}

#[test]
fn clear_survives_a_notice_write_failure() {
    let (world, phone) = enrolled_with("ticket-hold-notice-failure", false);
    let id = ticket(&world, "example/widgets", "A", "", None);
    world
        .store
        .set_merge_hold(id, true, "surveyor", Some("guard"))
        .unwrap();
    crate::store::testing::execute(
        &world.store,
        "CREATE TRIGGER refuse_hold_notice BEFORE INSERT ON posts BEGIN SELECT RAISE(ABORT, 'notice unavailable'); END",
        [],
    );
    let path = format!("/api/tickets/{id}/hold");
    let (code, value) = pressed(
        &world,
        &phone,
        &path,
        &json!({"merge_only":true,"clear":true,"confirm":true}).to_string(),
    );
    assert_eq!(code, "200", "{value}");
    assert!(world.store.merge_hold(id).unwrap().is_none());
    assert_eq!(activity_count(&world, id, "merge hold changed"), 1);
}

#[test]
fn merge_hold_write_validates_reason_and_date() {
    let (world, phone) = enrolled_with("ticket-merge-hold", false);
    let id = ticket(&world, "example/widgets", "A", "", None);
    let path = format!("/api/tickets/{id}/hold");
    for body in [
        json!({"merge_only":true}),
        json!({"merge_only":true,"why":"  "}),
        json!({"merge_only":true,"why":"guard","until":"2027-01-01"}),
    ] {
        let (code, value) = pressed(&world, &phone, &path, &body.to_string());
        assert_eq!(code, "400", "{value}");
        assert!(world.store.merge_hold(id).unwrap().is_none());
    }
    let (code, value) = pressed(
        &world,
        &phone,
        &path,
        &json!({"merge_only":true,"why":"guard"}).to_string(),
    );
    assert_eq!(code, "200", "{value}");
    let hold = world.store.merge_hold(id).unwrap().unwrap();
    assert_eq!((hold.by.as_str(), hold.why.as_str()), ("owner", "guard"));
    let (code, value) = pressed(
        &world,
        &phone,
        &path,
        &json!({"merge_only":true,"why":"guard"}).to_string(),
    );
    assert_eq!(code, "200", "{value}");
    assert_eq!(activity_count(&world, id, "merge hold changed"), 1);
}

#[test]
fn closing_requires_a_challenge_and_confirmation_for_running_work() {
    let (world, phone) = enrolled_with("ticket-close", false);
    let id = ticket(&world, "example/widgets", "A", "", None);
    let path = format!("/api/tickets/{id}/close");
    let missing = json!({"reason":"duplicate"});
    let (code, _) = write(&world, &phone, &path, &missing);
    assert_eq!(code, "401");
    let (code, _) = pressed(&world, &phone, &path, &missing.to_string());
    assert_eq!(code, "400");
    let run = world.store.start_run(id, "mac").unwrap();
    world
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    let body = json!({"reason":"abandoned"});
    let (code, value) = pressed(&world, &phone, &path, &body.to_string());
    assert_eq!(code, "409", "{value}");
    assert!(value["detail"].to_string().contains("running job"));
    let (code, value) = pressed(
        &world,
        &phone,
        &path,
        &json!({"reason":"abandoned","confirm":true}).to_string(),
    );
    assert_eq!(code, "200", "{value}");
    let event = world
        .store
        .events(id)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "close.requested")
        .unwrap();
    assert_eq!(event.payload["by"], "owner");
    assert_eq!(activity_count(&world, id, "close requested"), 1);
    let before = world.store.events(id).unwrap().len();
    let (code, value) = pressed(
        &world,
        &phone,
        &path,
        &json!({"reason":"abandoned","confirm":true}).to_string(),
    );
    assert_eq!(code, "200", "{value}");
    assert_eq!(world.store.events(id).unwrap().len(), before);
    assert_eq!(activity_count(&world, id, "close requested"), 1);
    world.store.close_ticket(id).unwrap();
    let (code, value) = pressed(&world, &phone, &path, &body.to_string());
    assert_eq!(
        (code.as_str(), value["error"].as_str()),
        ("409", Some("closed"))
    );
}

#[test]
fn duplicate_close_links_target_and_closes_clean_ticket() {
    let (world, phone) = enrolled_with("ticket-close-duplicate", false);
    let id = ticket(&world, "example/widgets", "A", "", None);
    let target = ticket(&world, "example/widgets", "B", "", None);
    let path = format!("/api/tickets/{id}/close");
    let (code, _) = pressed(
        &world,
        &phone,
        &path,
        &json!({"reason":"duplicate","into":id.to_string()}).to_string(),
    );
    assert_eq!(code, "400");
    let (code, value) = pressed(
        &world,
        &phone,
        &path,
        &json!({"reason":"duplicate","into":target.to_string()}).to_string(),
    );
    assert_eq!(code, "200", "{value}");
    assert_eq!(
        world.store.ticket(id).unwrap().state,
        crate::store::TicketState::Closed
    );
    let event = world
        .store
        .events(id)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "close.requested")
        .unwrap();
    assert_eq!(event.payload["into"], json!(target));
    assert_eq!(event.payload["by"], "owner");
}

#[test]
fn closing_an_open_pr_asks_before_requesting_preserved_close() {
    let (world, phone) = enrolled_with("ticket-close-pr", false);
    let id = ticket(&world, "example/widgets", "A", "", None);
    world
        .store
        .append_event(id, "open_pr.done", &json!({"pr":42}))
        .unwrap();
    let path = format!("/api/tickets/{id}/close");
    let before = world.store.events(id).unwrap().len();
    let (code, value) = pressed(
        &world,
        &phone,
        &path,
        &json!({"reason":"wont-do"}).to_string(),
    );
    assert_eq!(code, "409", "{value}");
    assert!(value["detail"].to_string().contains("open PR"));
    assert_eq!(world.store.events(id).unwrap().len(), before);
    let (code, value) = pressed(
        &world,
        &phone,
        &path,
        &json!({"reason":"wont-do","confirm":true}).to_string(),
    );
    assert_eq!(code, "200", "{value}");
    let events = world.store.events(id).unwrap();
    assert!(
        events
            .iter()
            .any(|row| row.name == "close.requested" && row.payload["by"] == "owner")
    );
    assert!(
        !events
            .iter()
            .any(|row| row.name == "merge.done" || row.name == "after_merge.done")
    );
}

#[test]
fn ticket_writes_read_history_once_even_with_multiple_changes() {
    use crate::store::testing::count_operation;
    let (mut world, phone) = enrolled_with("ticket-write-history", false);
    for part in ["labels", "close"] {
        let id = ticket(&world, "example/widgets", "A", "", None);
        for revision in 0..80 {
            world
                .store
                .append_event(id, "ticket.edited", &json!({"revision":revision}))
                .unwrap();
        }
        let path = format!("/api/tickets/{id}/{part}");
        let counted = count_operation(&mut world.store);
        let (code, value) = if part == "labels" {
            write(&world, &phone, &path, &json!({"add":["one","two"]}))
        } else {
            pressed(
                &world,
                &phone,
                &path,
                &json!({"reason":"abandoned"}).to_string(),
            )
        };
        assert_eq!(code, "200", "{value}");
        let rows = counted.taken().event_rows;
        let limit = if part == "close" { 20 } else { 100 };
        assert!(
            rows < limit,
            "{part} read {rows} event rows for 80 history events"
        );
    }
}

#[test]
fn ticket_action_challenges_cannot_be_reused() {
    let (world, phone) = enrolled_with("ticket-action-replay", false);
    for (part, body) in [
        ("hold", json!({"until":"2027-01-01"})),
        ("close", json!({"reason":"abandoned"})),
    ] {
        let id = ticket(&world, "example/widgets", "A", "", None);
        let path = format!("/api/tickets/{id}/{part}");
        let body = body.to_string();
        let (code, challenge) = write(
            &world,
            &phone,
            "/auth/challenge",
            &json!({"method":"POST", "path":path, "body":body}),
        );
        assert_eq!(code, "200");
        let header = format!(
            "X-Yard-Challenge: {}\r\n",
            challenge["id"].as_str().unwrap()
        );
        let first = send_with(
            world.addr,
            Some(&phone.session),
            "POST",
            &path,
            &body,
            &header,
        );
        assert_eq!(status(&first), "200");
        let count = world.store.events(id).unwrap().len();
        let second = send_with(
            world.addr,
            Some(&phone.session),
            "POST",
            &path,
            &body,
            &header,
        );
        assert_eq!(status(&second), "401");
        assert_eq!(world.store.events(id).unwrap().len(), count);
    }
}
