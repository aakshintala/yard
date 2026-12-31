//! What a role's sheet reads through a socket beyond its fixtures: why it
//! is stuck, its running jobs, and the true total of its threads
//! (D-1424-1). The rules are tested in `store/role_sheet/tests.rs`.

use super::tickets::json_of;
use super::*;
use crate::store::testing::{ended_activation, running_activation};
use crate::store::{NewPost, PostKind};

#[test]
fn a_stuck_role_gives_its_cause_and_each_running_job() {
    let world = world_config(
        "role-sheet-jobs",
        "\n[roles]\nstandup_chair = \"flywheel\"\n\n[roles.flywheel]\n",
    );
    // `ended_activation` ends `settled`, so a role with one is idle.
    ended_activation(&world.store, "flywheel", (1, 2), [None; 5], "h");
    let idle = json_of(&world, "/api/roles/flywheel");
    assert_eq!(idle["state"], "idle");
    assert_eq!(idle["cause"], Value::Null);
    assert_eq!(idle["idle_since"], 2);

    running_activation(&world.store, "flywheel");
    running_activation(&world.store, "flywheel");
    let working = json_of(&world, "/api/roles/flywheel");
    let job = json!({
        "subject": "Its improvement work", "started_at": 0, "ticket": null, "post": null,
    });
    assert_eq!(working["state"], "working");
    assert_eq!(working["idle_since"], Value::Null);
    assert_eq!(working["running"], json!([job, job]));
    assert_eq!(working["queued"], 0);
}

#[test]
fn the_threads_read_for_a_role_gives_the_total_past_one_page() {
    let world = world("role-sheet-total", Duration::from_secs(5));
    let open = |n: usize| {
        let new = NewPost {
            sender: "owner".to_string(),
            addressee: Some("flywheel".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: format!("Thread {n}"),
        };
        world.store.new_post(&new).unwrap().id
    };
    let ids: Vec<i64> = (0..23).map(open).collect();
    world.store.resolve_topic(ids[0], "yardd", None).unwrap();

    let first = json_of(&world, "/api/topics?state=any&role=flywheel");
    assert_eq!(first["total"], 23);
    assert_eq!(first["topics"].as_array().unwrap().len(), 20);
    let before = first["next_before"].as_i64().unwrap();
    let rest = json_of(
        &world,
        &format!("/api/topics?state=any&role=flywheel&before={before}"),
    );
    assert_eq!(rest["total"], 23);
    assert_eq!(rest["topics"].as_array().unwrap().len(), 3);

    // The open list is a different count, so it gives none.
    let open = json_of(&world, "/api/topics?role=flywheel");
    assert_eq!(open.get("total"), None);
}

#[test]
fn a_role_with_no_status_has_nulls_and_an_unknown_role_is_404() {
    let world = world("roles-empty", Duration::from_secs(5));
    let roles = json_of(&world, "/api/roles");
    assert_eq!(
        roles["roles"][0],
        json!({"name": "surveyor", "doing": null, "since": null,
            "machines": {"default_host": "lane-host", "placements": [], "active": []}})
    );
    let sheet = json_of(&world, "/api/roles/switchyard");
    assert_eq!(
        sheet,
        json!({
            "name": "switchyard",
            "machines": {"default_host": "lane-host", "placements": [], "active": []},
            "doing": null,
            "since": null,
            "waiting": [],
            // No `[roles.<name>]` table: yard does not run it as jobs.
            "state": null,
            "cause": null,
            "idle_since": null,
            "running": [],
            "queued": 0,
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
        let answer = owner_get(&world, path);
        assert_eq!(status(&answer), "404", "{path}");
        assert_eq!(header(&answer, "cache-control"), Some("no-store"));
    }
}
