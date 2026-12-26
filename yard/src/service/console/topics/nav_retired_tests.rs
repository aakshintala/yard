//! `retired` of `GET /api/nav`: roles that left the config (t-1692).

use serde_json::{Value, json};

use super::nav;
use crate::store::picture_samples::png;
use crate::store::{OWNER, Store};

const WITH: [&str; 2] = ["flywheel", "design"];
const WITHOUT: [&str; 1] = ["flywheel"];

fn read(store: &Store, roles: &[&str]) -> Value {
    nav(store, roles, &[], false).unwrap()
}

/// The ids of an object keyed by role.
fn ids(entries: &Value) -> Vec<&str> {
    entries
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

#[test]
fn a_role_that_leaves_the_config_is_retired_with_its_picture_and_name() {
    let (store, _clock) = crate::store::testing::store();
    let hash = store
        .set_picture("design", &png(200, 200), "design")
        .unwrap()
        .hash;
    store.set_role_name("design", "Lantern", &WITH).unwrap();
    store.set_picture(OWNER, &png(100, 100), OWNER).unwrap();
    let before = read(&store, &WITH);
    assert_eq!(before["retired"], json!({}));

    let gone = read(&store, &WITHOUT);
    assert_eq!(ids(&gone["retired"]), ["design"], "the owner is no role");
    let entry = &gone["retired"]["design"];
    assert_eq!(entry["name"], "Lantern");
    assert_eq!(entry["picture"], hash.as_str());
    assert_eq!(entry["mark"], before["roles"]["design"]["mark"]);
    assert_eq!(ids(&gone["roles"]), ["flywheel"]);
    let direct = gone["direct"].as_array().unwrap();
    assert!(direct.iter().all(|row| row["role"] != "design"));

    let back = read(&store, &WITH);
    assert_eq!(back["retired"], json!({}));
    assert_eq!(back["roles"]["design"], before["roles"]["design"]);
}

#[test]
fn a_retired_role_whose_name_another_role_took_has_none() {
    let (store, _clock) = crate::store::testing::store();
    store
        .set_picture("design", &png(200, 200), "design")
        .unwrap();
    store.set_role_name("design", "Lantern", &WITH).unwrap();
    store
        .set_role_name("flywheel", "Lantern", &WITHOUT)
        .unwrap();
    let gone = read(&store, &WITHOUT);
    assert_eq!(gone["retired"]["design"]["name"], Value::Null);
    assert_eq!(gone["roles"]["flywheel"]["name"], "Lantern");
}

/// A name or a picked mark alone keeps a role among the retired.
#[test]
fn a_name_or_a_mark_alone_makes_a_retired_role() {
    let (store, _clock) = crate::store::testing::store();
    store.set_role_name("design", "Lantern", &WITH).unwrap();
    store
        .set_mark(
            &["switchyard"],
            "switchyard",
            Some("key"),
            None,
            "switchyard",
        )
        .unwrap();
    let gone = read(&store, &WITHOUT);
    assert_eq!(ids(&gone["retired"]), ["design", "switchyard"]);
    assert_eq!(gone["retired"]["switchyard"]["mark"]["glyph"], "key");
    assert_eq!(gone["retired"]["design"]["picture"], Value::Null);
}

/// Only the roles `[roles]` names are current (t-1708).
#[test]
fn a_config_naming_its_roles_has_no_others() {
    let tables =
        "\n[roles]\nstandup_chair = \"chief\"\n[roles.chief]\n[roles.fiber]\n[roles.yard]\n";
    let text = format!("{}{tables}", crate::config::testing::text("yard.db"))
        .replacen("role = \"flywheel\"", "role = \"yard\"", 1)
        .replacen(
            "unknown_filer = \"surveyor\"",
            "unknown_filer = \"yard\"",
            1,
        );
    let config = crate::config::Config::parse(&text, std::path::Path::new("")).unwrap();
    let (store, _clock) = crate::store::testing::store();
    let gone = read(&store, &config.role_names());
    assert_eq!(ids(&gone["roles"]), ["chief", "fiber", "yard"]);
}

/// t-1708: with only chief, fiber and yard configured, the old team's three
/// roles are retired once they have posted, by their posts alone. The owner,
/// yardd and a lane post too and are no roles.
#[test]
fn the_old_teams_roles_are_retired_when_they_have_posted() {
    let tables =
        "\n[roles]\nstandup_chair = \"chief\"\n[roles.chief]\n[roles.fiber]\n[roles.yard]\n";
    let text = crate::config::testing::only("yard.db", "yard") + tables;
    let config = crate::config::Config::parse(&text, std::path::Path::new("")).unwrap();
    let current = ["chief", "fiber", "yard"];
    let (store, _clock) = crate::store::testing::store();
    let before = read(&store, &config.role_names());
    assert_eq!(before["retired"], json!({}), "none has posted");

    for sender in [
        "surveyor",
        "flywheel",
        "switchyard",
        "yard",
        "owner",
        "yardd",
        "lane-t-5",
    ] {
        store
            .new_post(&crate::store::NewPost {
                sender: sender.to_string(),
                addressee: Some("flywheel".to_string()),
                kind: crate::store::PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "a note".to_string(),
            })
            .unwrap();
    }
    let nav = read(&store, &config.role_names());
    assert_eq!(ids(&nav["roles"]), current);
    let direct = nav["direct"].as_array().unwrap();
    let mut direct: Vec<&str> = direct
        .iter()
        .map(|row| row["role"].as_str().unwrap())
        .collect();
    direct.sort_unstable();
    assert_eq!(direct, current);
    assert_eq!(ids(&nav["retired"]), ["flywheel", "surveyor", "switchyard"]);
}

/// t-1708: a role that only posted is retired under its derived mark. The
/// senders that never were roles are not.
#[test]
fn a_role_that_only_posted_is_retired_with_its_derived_mark() {
    let current = ["chief", "fiber", "yard"];
    let (store, _clock) = crate::store::testing::store();
    for sender in [
        "design",
        "coordinator",
        "owner",
        "admin",
        "yardd",
        "lane",
        "t-5",
        "lane-t-5",
    ] {
        store
            .new_post(&crate::store::NewPost {
                sender: sender.to_string(),
                addressee: Some("chief".to_string()),
                kind: crate::store::PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "a note".to_string(),
            })
            .unwrap();
    }
    assert!(store.picture_hashes().unwrap().is_empty());
    assert!(store.role_names().unwrap().is_empty());
    assert!(store.picked_marks().unwrap().is_empty());

    let nav = read(&store, &current);
    assert_eq!(ids(&nav["retired"]), ["coordinator", "design"]);
    assert_eq!(ids(&nav["roles"]), current);
    let direct = nav["direct"].as_array().unwrap();
    let mut direct: Vec<&str> = direct
        .iter()
        .map(|row| row["role"].as_str().unwrap())
        .collect();
    direct.sort_unstable();
    assert_eq!(direct, current);
    let marks = store
        .marks(&["chief", "fiber", "yard", "coordinator", "design"])
        .unwrap();
    for role in ["coordinator", "design"] {
        assert_eq!(nav["retired"][role]["mark"], json!(marks[role].mark));
    }
}
