//! The owner's model and effort pick per thread, through a socket
//! (console-api.md, "Model picks"; t-2622).

use serde_json::{Value, json};

use super::passkey::{Authenticator, enrolled_in};
use super::threads::{ok, post, refused, reply};
use super::tickets::json_of;
use super::{World, world_at};
use crate::store::{PostKind, moved_conversation};

/// Flywheel offers Sonnet, where a new thread starts, and its own `model`.
const SETTING: &str = "\n[roles.flywheel.owner_threads]\nstart = \"sonnet\"\n\
    sonnet = { model = \"claude-sonnet-t\", effort = \"low\", family = \"anthropic\" }\n";

fn world(name: &str) -> (World, Authenticator) {
    let timeout = std::time::Duration::from_secs(5);
    enrolled_in(world_at(name, timeout, None, Some(false), SETTING))
}

/// A new Direct message to flywheel, with `more` in its body.
fn open(world: &World, phone: &Authenticator, mut more: Value) -> i64 {
    more["text"] = json!("A message.");
    more["to"] = json!("flywheel");
    ok(world, phone, "/api/topics", more)["topic"]
        .as_i64()
        .unwrap()
}

fn read(world: &World, id: i64) -> Value {
    json_of(world, &format!("/api/topics/{id}"))
}

fn picks(value: &Value) -> Value {
    json!([
        value["model_pick"],
        value["effort_pick"],
        value["model_now"]
    ])
}

#[test]
fn a_pick_is_kept_per_direct_thread_and_a_half_left_out_stays() {
    let (world, phone) = world("picks-kept");
    let first = open(&world, &phone, json!({"model": "opus"}));
    let second = open(&world, &phone, json!({}));
    let path = format!("/api/topics/{first}/model");
    ok(&world, &phone, &path, json!({"effort": "high"}));
    assert_eq!(
        picks(&read(&world, first)),
        json!(["opus", "high", "Sonnet"])
    );
    assert_eq!(
        picks(&read(&world, second)),
        json!(["auto", "auto", "Sonnet"])
    );
    let path = format!("/api/topics/{first}/reply");
    ok(
        &world,
        &phone,
        &path,
        json!({"text": "More.", "model": "haiku"}),
    );
    ok(&world, &phone, &path, json!({"text": "And more."}));
    let page = json_of(&world, "/api/direct/flywheel");
    let rows: Vec<Value> = page["topics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| json!([row["id"], row["model_pick"], row["effort_pick"]]))
        .collect();
    assert_eq!(
        rows,
        [
            json!([first, "haiku", "high"]),
            json!([second, "auto", "auto"])
        ]
    );
}

#[test]
fn a_pick_is_refused_for_an_unknown_value_or_a_thread_the_owner_did_not_start() {
    let (world, phone) = world("picks-refused");
    let standing = moved_conversation(&world.store, "flywheel");
    let own = open(&world, &phone, json!({}));
    let note = post("flywheel", "owner", PostKind::Post, None, "A note.");
    let theirs = world.store.new_post(&note).unwrap().id;
    let before = json_of(&world, "/api/direct/flywheel")["topics"].clone();
    for (path, body) in [
        (format!("/api/topics/{own}/model"), json!({})),
        (format!("/api/topics/{own}/model"), json!({"model": "gpt"})),
        (format!("/api/topics/{own}/model"), json!({"effort": "max"})),
        (
            format!("/api/topics/{theirs}/model"),
            json!({"model": "opus"}),
        ),
        (
            format!("/api/topics/{standing}/model"),
            json!({"model": "opus"}),
        ),
        (
            format!("/api/topics/{theirs}/reply"),
            json!({"text": "No.", "model": "opus"}),
        ),
        (
            "/api/topics".to_string(),
            json!({"text": "No.", "to": "flywheel", "model": "gpt"}),
        ),
    ] {
        refused(&world, &phone, &path, body, "400");
    }
    // Nothing was written: no new thread, no refused reply.
    assert_eq!(json_of(&world, "/api/direct/flywheel")["topics"], before);
    assert_eq!(read(&world, theirs)["posts"].as_array().unwrap().len(), 1);
    assert_eq!(picks(&read(&world, theirs)), json!([null, null, null]));
}

#[test]
fn reads_name_each_replys_model_and_the_picks_a_role_offers() {
    let (world, phone) = world("picks-reads");
    let root = open(&world, &phone, json!({}));
    let answer = reply(&world, "flywheel", root, "An answer.");
    let db = rusqlite::Connection::open(world.dir.join("yard.db")).unwrap();
    db.execute(
        "INSERT INTO activations (id, role, subject_kind, state, key, queued_at, model,
             owner_thread, owner_normal, wake_model)
         VALUES (900, 'flywheel', 'due', 'running', 'k', 1, 'claude-opus-t:medium', ?1,
             'claude-opus-t:medium', 0)",
        [root],
    )
    .unwrap();
    db.execute("UPDATE posts SET activation = 900 WHERE id = ?1", [answer])
        .unwrap();
    let thread = read(&world, root);
    let models: Vec<&Value> = thread["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|post| &post["model"])
        .collect();
    assert_eq!(models, [&Value::Null, &json!("Opus")]);
    let nav = json_of(&world, "/api/nav");
    let offered = |name: &str| {
        let rows = nav["direct"].as_array().unwrap();
        let row = rows.iter().find(|row| row["role"] == name).unwrap();
        json!([row["models"], row["efforts"]])
    };
    assert_eq!(
        offered("flywheel"),
        json!([["sonnet", "opus"], ["low", "medium", "high"]])
    );
    assert_eq!(offered("surveyor"), json!([[], []]));
}
