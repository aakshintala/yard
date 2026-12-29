//! `GET /api/roles` and `GET /api/roles/{name}` through a socket, from a
//! store seeded with the fixtures' role statuses and posts.

use std::time::Duration;

use super::tickets::{at, json_of, rebuilt, ticket_n};
use super::*;
use crate::store::testing::{ended_activation, queued_activations, running_on_ticket};
use crate::store::{
    CommitmentState, DecisionKind, LessonKind, NewLesson, NewPost, NewReach, PostKind, ReachKind,
};
use crate::types::{TicketId, Timestamp};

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
        .new_post_tagged(
            &NewPost {
                sender: sender.to_string(),
                addressee: Some("all".to_string()),
                kind,
                ticket,
                reply_to: None,
                body: body.to_string(),
            },
            &[],
        )
        .unwrap();
}

fn set(world: &World, ms: i64, role: &str, doing: &str, waiting: &[&str]) {
    at(world, ms);
    let waiting: Vec<String> = waiting.iter().map(|item| item.to_string()).collect();
    world
        .store
        .set_role_status(&crate::config::testing::ROLES, role, doing, &waiting)
        .unwrap();
}

fn surveyor_repo_decisions(world: &World) -> Value {
    json_of(world, "/api/roles/surveyor")["repo_decisions"].clone()
}

#[test]
fn role_reads_rebuild_the_fixtures() {
    // Tables with no charter: yard says the roles are run as jobs, so the
    // sheet has a state, and no post here queues one.
    let world = world_config(
        "roles",
        "\n[roles]\nstandup_chair = \"switchyard\"\n\
         \n[roles.surveyor]\nmax_tokens_per_day = 1000000\n\
         \n[roles.flywheel]\nmax_tokens_per_day = 1000000\n\
         \n[roles.switchyard]\nmax_tokens_per_day = 1000000\n",
    );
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
            major: false,
            repos: vec!["example/yard".to_string()],
        };
        // Surveyor, to whom it is addressed, ratifies it (roles.md
        // section 2b).
        let new = NewPost {
            sender: "flywheel".to_string(),
            addressee: Some("surveyor".to_string()),
            kind: PostKind::Decision,
            ticket: None,
            reply_to: None,
            body: text.to_string(),
        };
        let post = world.store.new_post_reaching(&new, Some(&asked)).unwrap();
        let ratify = NewPost {
            sender: "surveyor".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(post.id),
            body: format!("RATIFIED P-{}", post.id),
        };
        world.store.new_post(&ratify).unwrap();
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
        PostKind::Post,
        None,
        "Yesterday.",
    );
    write(
        &world,
        1_796_170_000_000,
        "flywheel",
        PostKind::Post,
        None,
        "A note.",
    );
    write(
        &world,
        1_796_197_200_000,
        "switchyard",
        PostKind::Post,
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
        PostKind::Post,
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
        PostKind::Post,
        None,
        "Red main cause: runner timeout, not t-35\nRevert #47 closed\nLaunches resumed",
    );
    write(
        &world,
        1_796_212_320_000,
        "surveyor",
        PostKind::Post,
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
        PostKind::Post,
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
        PostKind::Post,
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
    // Surveyor's last job ended well, flywheel runs one with another
    // queued, and switchyard's has waited over 10 minutes.
    let ended = (1_796_220_700_000, 1_796_220_900_000);
    ended_activation(&world.store, "surveyor", ended, [None; 5], "h");
    running_on_ticket(&world.store, "flywheel", t38.0, 1_796_220_800_000);
    queued_activations(&world.store, "flywheel", 1, 1_796_221_100_000);
    queued_activations(&world.store, "switchyard", 1, 1_796_220_000_000);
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
    // A role's plain post is on the board, not on its sheet.
    assert_eq!(kinds, ["decision", "alert", "alert", "decision"]);
    assert_eq!(
        flywheel["posts"][0]["decision"],
        json!({"id": "D-56-1", "ratified_by": "surveyor", "ratified_at": 1_796_131_000_000_i64})
    );
    assert_eq!(
        flywheel["posts"][3]["decision"],
        json!({"id": null, "ratified_by": null, "ratified_at": null})
    );
    assert_eq!(flywheel["posts"][1]["decision"], Value::Null);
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
    assert_eq!(surveyor["posts"][0]["decision"]["ratified_at"], Value::Null);
    assert_eq!(surveyor["posts"][0]["ticket"], "t-58");
}

const TWO_ROLES: &str =
    "\n[roles]\nstandup_chair = \"coordinator\"\n\n[roles.coordinator]\n\n[roles.design]\n";

#[test]
fn the_roles_are_the_configs_roles_tables_in_file_order() {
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
            json!("surveyor"),
            json!("flywheel"),
            json!("switchyard"),
            json!("coordinator"),
            json!("design")
        ]
    );
    assert_eq!(status(&owner_get(&world, "/api/roles/coordinator")), "200");
    assert_eq!(status(&owner_get(&world, "/api/roles/surveyor")), "200");
}

#[test]
fn the_example_configs_three_tables_are_its_roles() {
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
        Some(_) => PostKind::Post,
        None => PostKind::Post,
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
        json!([{ "kind": "unstarted", "role": "flywheel", "count": 2, "since": at, "topic": null }])
    );
    board_post(&world, "flywheel", None, Some(first));
    board_post(&world, "flywheel", None, Some(second));
    assert_eq!(json_of(&world, "/api/system")["trouble"], json!([]));
}

/// A caller's jobs (t-1211) show under the caller in the console: the
/// chief's as a role, and the `owner` identity's though it is no role.
#[test]
fn a_callers_jobs_and_spend_show_in_its_activations_read() {
    let world = world("roles-callers", Duration::from_secs(5));
    for (caller, tokens, cost) in [("switchyard", 700, 0.5), ("owner", 900, 1.25)] {
        let helper = world.store.new_caller_helper(caller, "model-a").unwrap();
        world
            .store
            .finish_helper(
                helper.id,
                crate::ports::job_runner::JobState::Succeeded,
                "",
                (
                    Some(tokens),
                    &crate::ports::job_runner::Usage {
                        cost_usd: Some(cost),
                        ..Default::default()
                    },
                ),
                None,
            )
            .unwrap();
        let read = json_of(&world, &format!("/api/roles/{caller}/activations?days=1"));
        let day = &read["days"][0];
        assert_eq!(day["delegated_jobs"], 1, "{caller}: {read}");
        assert_eq!(day["delegated_tokens"], tokens, "{caller}: {read}");
    }
    let list = json_of(&world, "/api/roles");
    assert_eq!(list["callers"][0]["name"], "owner", "{list}");
}

/// `GET /api/roles/{name}/activations` rebuilds its fixture: the last
/// seven UTC days of flywheel's activations beside its long session's
/// recorded days, and each activation in them.
#[test]
fn a_roles_activations_rebuild_the_fixture() {
    let world = world("roles-activations", Duration::from_secs(5));
    // 00:00 UTC on 2026-12-02 is 1_796_169_600_000.
    const DAY: i64 = 86_400_000;
    let today = 1_796_169_600_000;
    let ended = crate::store::testing::ended_activation;
    ended(
        &world.store,
        "flywheel",
        (today - 3 * DAY + 3_600_000, today - 3 * DAY + 4_500_000),
        [
            Some(6),
            Some(91_200),
            Some(18_400),
            Some(2_950),
            Some(900_000),
        ],
        "4c1f9a7e20d1b6aa",
    );
    ended(
        &world.store,
        "flywheel",
        (today + 7_200_000, today + 7_980_000),
        [
            Some(8),
            Some(108_073),
            Some(25_027),
            Some(3_619),
            Some(780_000),
        ],
        "4c1f9a7e20d1b6aa",
    );
    // A job whose record gave no usage.
    ended(
        &world.store,
        "flywheel",
        (today + 30_000_000, today + 30_600_000),
        [None, None, None, None, None],
        "4c1f9a7e20d1b6aa",
    );
    // Another role's activation is not on flywheel's table.
    ended(
        &world.store,
        "surveyor",
        (today + 8_000_000, today + 8_600_000),
        [Some(1), Some(2), Some(3), Some(4), Some(5)],
        "0d2e5b7c11aa9f30",
    );
    let session = |day: &str, turns| crate::store::SessionDay {
        role: "flywheel".to_string(),
        day: day.to_string(),
        tokens_in: 412,
        cache_read: 9_830_000,
        cache_write: 402_000,
        tokens_out: 61_400,
        wall_ms: 21_600_000,
        turns,
        recorded_by: "flywheel".to_string(),
        recorded_at: Timestamp(today + 40_000_000),
        cost_usd: Some(41.2),
    };
    world
        .store
        .record_session_day(&session("2026-12-02", 37))
        .unwrap();
    world
        .store
        .record_session_day(&session("2026-11-29", 52))
        .unwrap();
    write(
        &world,
        today + 45_000_000,
        "flywheel",
        PostKind::Post,
        None,
        "Launches resumed",
    );
    let post = world
        .store
        .posts_from("flywheel", Timestamp(today), &[PostKind::Post]);
    let post = post.unwrap()[0].id;
    world
        .store
        .add_miss(post, "context", "flywheel", "missed the t-38 park")
        .unwrap();
    world
        .store
        .add_miss(post, "commitment", "surveyor", "said it would start t-56")
        .unwrap();
    at(&world, today + 50_000_000);

    let table = json_of(&world, "/api/roles/flywheel/activations?days=7");
    rebuilt("roles/flywheel/activations.json", &table);
    for name in ["surveyor", "switchyard"] {
        let other = json_of(&world, &format!("/api/roles/{name}/activations?days=7"));
        rebuilt(&format!("roles/{name}/activations.json"), &other);
    }
    let days = table["days"].as_array().unwrap();
    assert_eq!(days.len(), 7);
    assert_eq!(days[0]["day"], "2026-12-02");
    assert_eq!(days[0]["activations"], 2);
    assert_eq!(days[0]["tokens_out"], 3_619);
    assert_eq!(days[0]["session"]["turns"], 37);
    assert_eq!(
        (
            days[0]["misses_by_role"].clone(),
            days[0]["misses_by_others"].clone()
        ),
        (json!(1), json!(1))
    );
    assert_eq!(days[1]["session"], Value::Null);
    assert_eq!(days[3]["activations"], 1);
    assert_eq!(days[3]["session"]["turns"], 52);
    assert!(days[0].get("cost_usd").is_none(), "the API shows no cost");
    let rows = table["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["id"], "A-3");
    assert_eq!(rows[0]["tokens_in"], Value::Null);
    assert_eq!(rows[1]["stable_hash"], "4c1f9a7e");
    assert_eq!(json_of(&world, "/api/roles/flywheel/activations"), table);

    let answer = owner_get(&world, "/api/roles/nobody/activations");
    assert_eq!(status(&answer), "404", "{answer}");
    for bad in ["0", "91", "x"] {
        let answer = owner_get(
            &world,
            &format!("/api/roles/flywheel/activations?days={bad}"),
        );
        assert_eq!(status(&answer), "400", "{bad}: {answer}");
    }
}

/// An activation queued before the window that ended inside it is in the
/// day's totals, so it is in the rows too.
#[test]
fn an_activation_queued_before_the_window_and_ended_in_it_is_listed() {
    let world = world("roles-activations-edge", Duration::from_secs(5));
    let today = 1_796_169_600_000;
    crate::store::testing::ended_activation(
        &world.store,
        "flywheel",
        (today - 3_600_000, today + 3_600_000),
        [Some(1), Some(2), Some(3), Some(4), Some(5)],
        "4c1f9a7e20d1b6aa",
    );
    at(&world, today + 7_200_000);
    let table = json_of(&world, "/api/roles/flywheel/activations?days=1");
    assert_eq!(table["days"][0]["activations"], 1);
    assert_eq!(table["rows"].as_array().unwrap().len(), 1);
}

/// roles.md Amendment 2026-12-09: a role `yard role add` adds is listed
/// under Direct by the next `GET /api/nav`, the home screen's list, with no
/// restart; `yard role remove` drops its row.
#[test]
fn a_role_added_with_no_restart_is_listed_under_direct_and_a_removed_one_is_not() {
    let world = world("role-add-direct", Duration::from_secs(5));
    let path = crate::service::reload::tests::write(&world.dir, |text| text);
    let (config, file) = Config::load_with_file(&path).unwrap();
    world.live.replace(config, file);
    let direct = |world: &World| -> Vec<String> {
        json_of(world, "/api/nav")["direct"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["role"].as_str().unwrap().to_string())
            .collect()
    };
    assert!(!direct(&world).contains(&"scout".to_string()));
    let new = crate::service::roles_d::NewRole {
        name: "scout",
        charter: "# Scout\n\n## May decide\n\nWhat to scout.\n",
        model: "model-a",
        max_tokens_per_day: 1_000,
    };
    crate::service::roles_d::add(&world.live, &world.store, &world.shared, "admin", &new).unwrap();
    assert!(direct(&world).contains(&"scout".to_string()));
    crate::service::roles_d::remove(&world.live, &world.store, &world.shared, "admin", "scout")
        .unwrap();
    assert!(!direct(&world).contains(&"scout".to_string()));
}

/// `yard activation cost` and the console's role usage count the same
/// activation on the same day, the owner's.
#[test]
fn the_cost_and_the_console_put_an_activation_on_the_same_day_of_the_owners() {
    let world = world("roles-activations-zone", Duration::from_secs(5));
    world.clock.set_los_angeles();
    let ms = |text| crate::store::parse_at(text).unwrap().0;
    // 11:59 pm on the 23rd and 4:01 pm on the 24th, Pacific.
    for ended in ["2026-12-24T07:59Z", "2026-12-25T00:01Z"] {
        crate::store::testing::ended_activation(
            &world.store,
            "flywheel",
            (ms(ended) - 60_000, ms(ended)),
            [Some(1), Some(1), Some(1), Some(1), Some(1)],
            "4c1f9a7e20d1b6aa",
        );
    }
    at(&world, ms("2026-12-25T02:00Z"));
    let cost: Vec<(String, i64)> = world
        .store
        .cost_days(&["flywheel"], 3)
        .unwrap()
        .into_iter()
        .map(|row| (row.day, row.activations))
        .collect();
    let table = json_of(&world, "/api/roles/flywheel/activations?days=3");
    let shown: Vec<(String, i64)> = table["days"]
        .as_array()
        .unwrap()
        .iter()
        .map(|day| {
            (
                day["day"].as_str().unwrap().to_string(),
                day["activations"].as_i64().unwrap(),
            )
        })
        .collect();
    let days = [("2026-12-24", 1), ("2026-12-23", 1), ("2026-12-22", 0)];
    assert_eq!(cost, days.map(|(day, n)| (day.to_string(), n)));
    assert_eq!(shown, cost);
    assert_eq!(table["rows"].as_array().unwrap().len(), 2);
}
