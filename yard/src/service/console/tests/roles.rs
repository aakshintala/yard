//! `GET /api/roles` and `GET /api/roles/{name}` through a socket, from a
//! store seeded with the fixtures' role statuses and posts.

use std::time::Duration;

use super::tickets::{at, json_of, rebuilt, ticket_n};
use super::*;
use crate::store::{DecisionKind, NewPost, PostKind};
use crate::types::TicketId;

fn write(
    world: &World,
    ms: i64,
    sender: &str,
    kind: PostKind,
    ticket: Option<TicketId>,
    body: &str,
) {
    at(world, ms);
    world
        .store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: Some("all".to_string()),
            kind,
            ticket,
            reply_to: None,
            body: body.to_string(),
        })
        .unwrap();
}

fn set(world: &World, ms: i64, role: &str, doing: &str, waiting: &[&str]) {
    at(world, ms);
    let waiting: Vec<String> = waiting.iter().map(|item| item.to_string()).collect();
    world.store.set_role_status(role, doing, &waiting).unwrap();
}

#[test]
fn role_reads_rebuild_the_fixtures() {
    let world = world("roles", Duration::from_secs(5));
    let t38 = ticket_n(&world, 38, "example/fiber", "Split the panes", "", None);
    let t39 = ticket_n(&world, 39, "example/yard", "Base runs", "", None);
    let t56 = ticket_n(&world, 56, "example/fiber", "Tab order", "", None);
    let t58 = ticket_n(&world, 58, "example/fiber", "Status bar", "", None);
    let team = |ticket, text, by: Option<&str>| {
        world
            .store
            .record_decision(ticket, DecisionKind::Team, text, None, None, by)
            .unwrap()
    };
    team(
        t39,
        "The base run uses the base branch's tip.",
        Some("flywheel"),
    );
    team(t58, "t-58 gets a plan before a lane takes it.", None);
    team(t56, "Hold t-56 until t-38 lands.", Some("surveyor"));

    // 00:00 UTC is 1_796_169_600_000. Yesterday's post and a note are not on
    // the sheet.
    write(
        &world,
        1_796_160_000_000,
        "flywheel",
        PostKind::Report,
        None,
        "Yesterday.",
    );
    write(
        &world,
        1_796_170_000_000,
        "flywheel",
        PostKind::Note,
        None,
        "A note.",
    );
    write(
        &world,
        1_796_197_200_000,
        "switchyard",
        PostKind::Report,
        None,
        "Nightly backup pushed 03:00\nStore 41 MB",
    );
    write(
        &world,
        1_796_198_400_000,
        "flywheel",
        PostKind::Decision,
        None,
        "Box lane cap 3 → 4 while builds stay under 2 slots.",
    );
    write(
        &world,
        1_796_200_260_000,
        "surveyor",
        PostKind::Decision,
        Some(t39),
        "D-39-1: the base run uses the base branch's tip.",
    );
    write(
        &world,
        1_796_202_120_000,
        "surveyor",
        PostKind::Report,
        None,
        "Triage: 3 issues in; 2 ticketed (t-55, t-58), 1 duplicate of t-47",
    );
    write(
        &world,
        1_796_203_800_000,
        "switchyard",
        PostKind::Decision,
        None,
        "Mac build slots stay at 1 while the Mac is on battery.",
    );
    write(
        &world,
        1_796_207_460_000,
        "flywheel",
        PostKind::Alert,
        None,
        "Red main on yard at the t-35 merge. Launches held; revert PR #47 opened.",
    );
    write(
        &world,
        1_796_208_180_000,
        "flywheel",
        PostKind::Report,
        None,
        "Red main cause: runner timeout, not t-35\nRevert #47 closed\nLaunches resumed",
    );
    write(
        &world,
        1_796_212_320_000,
        "surveyor",
        PostKind::Report,
        Some(t58),
        "t-58 touches 2 modules: status bar, git watcher\nPlan first, then ready",
    );
    write(
        &world,
        1_796_212_500_000,
        "surveyor",
        PostKind::Decision,
        Some(t58),
        "D-58-1: t-58 gets a plan before a lane takes it.",
    );
    write(
        &world,
        1_796_214_000_000,
        "switchyard",
        PostKind::Report,
        None,
        "Codex quota 31%, resets Fri 00:00\nLight-tier reviews move to OpenCode",
    );
    set(
        &world,
        1_796_215_800_000,
        "switchyard",
        "waiting on your answer to Q-2 before installing the boot service",
        &["your answer to Q-2", "Codex quota reset, Fri 00:00"],
    );
    write(
        &world,
        1_796_219_760_000,
        "flywheel",
        PostKind::Alert,
        Some(t38),
        "t-38 parked twice on a merge conflict. Lane agent started.",
    );
    set(
        &world,
        1_796_219_760_000,
        "flywheel",
        "holding t-56 until t-38 lands",
        &[
            "CI on t-41",
            "t-38's lane agent to clear the conflict",
            "t-58's plan",
        ],
    );
    write(
        &world,
        1_796_219_880_000,
        "flywheel",
        PostKind::Decision,
        Some(t56),
        "D-56-1: hold t-56 until t-38 lands: both touch the dispatcher.",
    );
    write(
        &world,
        1_796_220_360_000,
        "flywheel",
        PostKind::Report,
        None,
        "Next free slots: t-55, t-56 (after t-38), t-58 (after its plan)",
    );
    set(
        &world,
        1_796_221_080_000,
        "surveyor",
        "triaging 4 new fiber issues",
        &["your answer to Q-1 (t-49)", "flywheel to ratify D-58-1"],
    );
    // Setting the same line again keeps its time.
    set(
        &world,
        1_796_221_100_000,
        "flywheel",
        "holding t-56 until t-38 lands",
        &[
            "CI on t-41",
            "t-38's lane agent to clear the conflict",
            "t-58's plan",
        ],
    );
    at(&world, 1_796_221_200_000);

    let roles = json_of(&world, "/api/roles");
    rebuilt("roles.json", &roles);
    let names: Vec<&str> = roles["roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|role| role["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["surveyor", "flywheel", "switchyard"]);
    assert_eq!(roles["roles"][1]["since"], 1_796_219_760_000_i64);

    for name in ["surveyor", "flywheel", "switchyard"] {
        let sheet = json_of(&world, &format!("/api/roles/{name}"));
        rebuilt(&format!("roles/{name}.json"), &sheet);
        assert!(sheet.get("topics").is_none(), "{name} repeats its topics");
    }

    let flywheel = json_of(&world, "/api/roles/flywheel");
    let kinds: Vec<&str> = flywheel["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|post| post["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["report", "decision", "alert", "report", "alert", "decision"]
    );
    assert_eq!(
        flywheel["posts"][1]["decision"],
        json!({"id": "D-56-1", "ratified_by": "surveyor", "ratified_at": null})
    );
    assert_eq!(
        flywheel["posts"][5]["decision"],
        json!({"id": null, "ratified_by": null, "ratified_at": null})
    );
    assert_eq!(flywheel["posts"][0]["decision"], Value::Null);
    assert_eq!(
        flywheel["posts"][3]["lines"],
        json!([
            "Red main cause: runner timeout, not t-35",
            "Revert #47 closed",
            "Launches resumed"
        ])
    );
    let surveyor = json_of(&world, "/api/roles/surveyor");
    assert_eq!(surveyor["posts"][0]["decision"]["id"], "D-58-1");
    assert_eq!(surveyor["posts"][0]["decision"]["ratified_by"], Value::Null);
    assert_eq!(surveyor["posts"][0]["ticket"], "t-58");
}

#[test]
fn a_role_with_no_status_has_nulls_and_an_unknown_role_is_404() {
    let world = world("roles-empty", Duration::from_secs(5));
    let roles = json_of(&world, "/api/roles");
    assert_eq!(
        roles["roles"][0],
        json!({"name": "surveyor", "doing": null, "since": null})
    );
    let sheet = json_of(&world, "/api/roles/switchyard");
    assert_eq!(
        sheet,
        json!({"name": "switchyard", "doing": null, "since": null, "waiting": [], "posts": []})
    );
    for path in [
        "/api/roles/owner",
        "/api/roles/nobody",
        "/api/roles/",
        "/api/roles/flywheel/x",
    ] {
        let answer = get(world.addr, path);
        assert_eq!(status(&answer), "404", "{path}");
        assert_eq!(header(&answer, "cache-control"), Some("no-store"));
    }
}
