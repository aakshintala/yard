//! `GET /api/roles` and `GET /api/roles/{name}` through a socket, from a
//! store seeded with the fixtures' role statuses and posts.

use std::time::Duration;

use super::tickets::{at, json_of, rebuilt, ticket_n};
use super::*;
use crate::store::{
    CommitmentState, DecisionKind, LessonKind, NewLesson, NewPost, NewReach, PostKind, ReachKind,
};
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
        .new_post_headed(
            &NewPost {
                sender: sender.to_string(),
                addressee: Some("all".to_string()),
                kind,
                ticket,
                reply_to: None,
                body: body.to_string(),
            },
            &[],
            &[],
            (sender != "owner" && kind != PostKind::Question)
                .then(|| body.lines().next().unwrap_or_default()),
        )
        .unwrap();
}

fn set(world: &World, ms: i64, role: &str, doing: &str, waiting: &[&str]) {
    at(world, ms);
    let waiting: Vec<String> = waiting.iter().map(|item| item.to_string()).collect();
    world
        .store
        .set_role_status(&crate::config::DEFAULT_ROLES, role, doing, &waiting)
        .unwrap();
}

fn surveyor_repo_decisions(world: &World) -> Value {
    json_of(world, "/api/roles/surveyor")["repo_decisions"].clone()
}

#[test]
fn role_reads_rebuild_the_fixtures() {
    let world = world("roles", Duration::from_secs(5));
    let t38 = ticket_n(&world, 38, "example/fiber", "Split the panes", "", None);
    let t39 = ticket_n(&world, 39, "example/yard", "Base runs", "", None);
    let t56 = ticket_n(&world, 56, "example/fiber", "Tab order", "", None);
    let t58 = ticket_n(&world, 58, "example/fiber", "Status bar", "", None);
    // Flywheel's repo decisions, posted yesterday: one whose document
    // ticket closed unmerged (lapsed), one pending, one recorded (not
    // shown).
    let t54 = ticket_n(&world, 59, "example/yard", "Worker doc", "", None);
    let t55 = ticket_n(&world, 60, "example/yard", "Contracts doc", "", None);
    let repo_decision = |ms, doc: &str, doc_ticket, text: &str| {
        at(&world, ms);
        let asked = NewReach {
            reach: Some(ReachKind::Repo),
            repo: Some("example/yard".to_string()),
            doc: Some(doc.to_string()),
            doc_ticket: Some(doc_ticket),
            replaces: None,
            repos: vec!["example/yard".to_string()],
        };
        let new = NewPost {
            sender: "flywheel".to_string(),
            addressee: Some("all".to_string()),
            kind: PostKind::Decision,
            ticket: None,
            reply_to: None,
            body: text.to_string(),
        };
        world.store.new_post_reaching(&new, Some(&asked)).unwrap();
    };
    repo_decision(
        1_796_130_000_000,
        "docs/design/worker.md",
        t54,
        "A worker never writes to the store directly; it goes through yardd.",
    );
    repo_decision(
        1_796_130_600_000,
        "docs/contracts.md",
        t39,
        "The store crate does not depend on the conductor.",
    );
    repo_decision(
        1_796_131_000_000,
        "docs/contracts.md",
        t55,
        "A migration file is named by its UTC time.",
    );
    world.store.close_ticket(t54).unwrap();
    world
        .store
        .append_event(t55, "merge.done", &json!({"commit": "abc"}))
        .unwrap();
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
    // Flywheel's lessons: one replaced by a rescope, so three are live and
    // four changed this week.
    let lesson = |ms, kind, scopes: &[&str], evidence: &str, text: &str| {
        at(&world, ms);
        let new = NewLesson {
            role: "flywheel".to_string(),
            kind,
            scopes: scopes.iter().map(|scope| scope.to_string()).collect(),
            evidence: evidence.to_string(),
            text: text.to_string(),
            replaces: None,
        };
        world.store.add_lesson(&new, 8000).unwrap().id
    };
    lesson(
        1_796_220_400_000,
        LessonKind::Command,
        &["always"],
        "P-15",
        "`yard wait --for flywheel` sleeps until a post arrives; do not loop on `yard read`",
    );
    lesson(
        1_796_220_410_000,
        LessonKind::Quirk,
        &["tool:gh"],
        "P-13",
        "`gh pr checks` lists a check twice while its rerun runs; read the newest",
    );
    let scoped = lesson(
        1_796_220_420_000,
        LessonKind::Fact,
        &["ticket:t-38"],
        "P-13",
        "a merge-conflict park on a pane split clears after main is merged by hand",
    );
    at(&world, 1_796_220_430_000);
    let scopes = ["ticket:t-38".to_string(), "repo:example/fiber".to_string()];
    world
        .store
        .rescope_lesson(scoped, &scopes, "P-14", 8000)
        .unwrap();
    // Commitments: one open, one fired by a park, one done (not shown).
    at(&world, 1_796_220_500_000);
    let commit = |role: &str, when: &str, then: &str| {
        world.store.add_commitment(role, when, then, 30).unwrap()
    };
    commit("flywheel", "ticket:t-38:merged", "start t-56");
    commit(
        "flywheel",
        "ticket:t-58:parked",
        "ask surveyor whether the plan covers the git watcher",
    );
    let done = commit("surveyor", "ticket:t-39:merged", "close the base-run topic");
    commit(
        "surveyor",
        "ticket:t-58:merged",
        "file the git watcher follow-up",
    );
    world
        .store
        .close_commitment(done.id, CommitmentState::Done, None)
        .unwrap();
    // A repeating one, which the park below fires and leaves open.
    world
        .store
        .add_repeating_commitment(
            "flywheel",
            "ticket:*:parked:questions",
            "read the questions and rule",
            30,
            Some(1_000_000),
        )
        .unwrap();
    at(&world, 1_796_220_600_000);
    world
        .store
        .append_event(
            t58,
            "parked",
            &json!({"step": "build", "reason": "questions", "seen": "x", "logs": []}),
        )
        .unwrap();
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
    let ids = |list: &Value| -> Vec<String> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(ids(&flywheel["lessons"]), ["L-1", "L-2", "L-4"]);
    assert_eq!(flywheel["lessons"][2]["replaces"], "L-3");
    assert_eq!(
        flywheel["lessons"][2]["scope"],
        json!(["repo:example/fiber", "ticket:t-38"])
    );
    assert_eq!(flywheel["lessons_changed_7d"], 4);
    assert_eq!(ids(&flywheel["commitments"]), ["C-1", "C-2", "C-5"]);
    let repeating = &flywheel["commitments"][2];
    assert_eq!(repeating["state"], "open");
    assert_eq!(repeating["repeat"], true);
    assert_eq!(repeating["fires"], 1);
    assert_eq!(repeating["tokens"], 0);
    assert_eq!(flywheel["commitments"][1]["repeat"], false);
    assert_eq!(flywheel["commitments"][1]["fires"], 1);
    let repo = &flywheel["repo_decisions"];
    assert_eq!(repo.as_array().unwrap().len(), 2, "{repo}");
    assert_eq!(repo[0]["state"], "lapsed");
    assert_eq!(repo[0]["doc_ticket"], "t-59");
    assert_eq!(repo[1]["state"], "pending");
    assert_eq!(surveyor_repo_decisions(&world), json!([]));
    assert_eq!(flywheel["commitments"][1]["state"], "fired");
    assert_eq!(
        flywheel["commitments"][1]["fired_at"],
        1_796_220_600_000_i64
    );
    let surveyor = json_of(&world, "/api/roles/surveyor");
    assert_eq!(ids(&surveyor["commitments"]), ["C-4"]);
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
        json!({
            "name": "switchyard",
            "doing": null,
            "since": null,
            "waiting": [],
            "posts": [],
            "lessons": [],
            "lessons_changed_7d": 0,
            "commitments": [],
            "repo_decisions": [],
        })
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

const TWO_ROLES: &str = "\n[roles.coordinator]\n\n[roles.design]\n";

#[test]
fn the_roles_are_the_built_ins_and_the_configs_roles_tables() {
    let world = world_config("roles-config", TWO_ROLES);
    let names: Vec<Value> = json_of(&world, "/api/roles")["roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|role| role["name"].clone())
        .collect();
    assert_eq!(
        names,
        [
            json!("coordinator"),
            json!("design"),
            json!("surveyor"),
            json!("flywheel"),
            json!("switchyard")
        ]
    );
    assert_eq!(status(&get(world.addr, "/api/roles/coordinator")), "200");
    assert_eq!(status(&get(world.addr, "/api/roles/surveyor")), "200");
}

#[test]
fn with_no_roles_table_the_three_defaults_are_the_roles() {
    let world = world("roles-default", Duration::from_secs(5));
    let names: Vec<Value> = json_of(&world, "/api/roles")["roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|role| role["name"].clone())
        .collect();
    assert_eq!(
        names,
        [json!("surveyor"), json!("flywheel"), json!("switchyard")]
    );
}

/// A post from `sender` to `to` (a note), or a reply into `reply_to`.
fn board_post(world: &World, sender: &str, to: Option<&str>, reply_to: Option<i64>) -> i64 {
    let kind = match reply_to {
        Some(_) => PostKind::Reply,
        None => PostKind::Note,
    };
    world
        .store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: to.map(String::from),
            kind,
            ticket: None,
            reply_to,
            body: "look".to_string(),
        })
        .unwrap()
        .id
}

#[test]
fn trouble_names_a_role_with_no_budget_whose_posts_started_nothing_until_it_writes() {
    let world = world_config("roles-trouble", "\n[roles.flywheel]\n");
    assert_eq!(json_of(&world, "/api/system")["trouble"], json!([]));
    let first = board_post(&world, "surveyor", Some("flywheel"), None);
    let at = world.store.post(first).unwrap().at.0;
    world.clock.advance(Duration::from_millis(10));
    let second = board_post(&world, "switchyard", Some("flywheel"), None);
    // The owner's post started flywheel: it does not count.
    board_post(&world, "owner", Some("flywheel"), None);
    assert_eq!(
        json_of(&world, "/api/system")["trouble"],
        json!([{ "role": "flywheel", "count": 2, "since": at }])
    );
    board_post(&world, "flywheel", None, Some(first));
    board_post(&world, "flywheel", None, Some(second));
    assert_eq!(json_of(&world, "/api/system")["trouble"], json!([]));
}
