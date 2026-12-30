//! Ticket read facts and owner text edits through the console.

use super::passkey::{enrolled_with, request};
use super::threads::{ok, write};
use super::tickets::{json_of, ticket};
use super::*;
use crate::store::Hold;
use crate::types::Timestamp;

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
    world.store.close_ticket(id).unwrap();
    let (status, closed) = write(&world, &phone, &edit, &json!({"at":3,"title":"No"}));
    assert_eq!(status, "409");
    assert_eq!(closed["error"], "closed");
}
