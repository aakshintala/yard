//! A role's standing topic in Direct (roles.md section 10; ticket R17),
//! through a socket.

use serde_json::{Value, json};

use super::passkey::enrolled_with;
use super::threads::{ok, post};
use super::tickets::json_of;
use crate::store::{NewPost, PostKind};

#[test]
fn direct_names_no_standing_topic_yet() {
    let (world, _phone) = enrolled_with("threads-standing", false);
    assert_eq!(
        json_of(&world, "/api/direct/surveyor")["standing"],
        Value::Null
    );
}

#[test]
fn direct_names_the_standing_topic_and_the_composer_replies_in_it_even_when_a_role_is_tagged_in() {
    let (world, phone) = enrolled_with("threads-standing-open", false);
    let roles = world.config.role_names();
    world.store.open_standing_topics(&roles).unwrap();
    let standing = world.store.standing_topic("flywheel").unwrap().unwrap();
    let direct = json_of(&world, "/api/direct/flywheel");
    assert_eq!(direct["standing"], json!(standing));
    let listed = |direct: &Value| -> Vec<i64> {
        direct["topics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_i64().unwrap())
            .collect()
    };
    assert!(listed(&direct).contains(&standing));
    // A newer split topic exists, and the composer still writes in the standing one.
    let newer = world
        .store
        .new_post(&post("flywheel", "owner", PostKind::Note, None, "A matter"))
        .unwrap()
        .id;
    assert_ne!(newer, standing);
    let sent = ok(
        &world,
        &phone,
        &format!("/api/topics/{standing}/reply"),
        json!({"text": "Hello again."}),
    );
    assert_eq!(
        world.store.topic(standing).unwrap().replies.len(),
        1,
        "{sent}"
    );
    // The role tags another role in: the topic has three members, and stays in Direct.
    world
        .store
        .new_post_placed(
            &NewPost {
                addressee: None,
                ..post("flywheel", "all", PostKind::Reply, Some(standing), "Look.")
            },
            &["surveyor".to_string()],
            &[],
            None,
            None,
        )
        .unwrap();
    assert_eq!(world.store.topic(standing).unwrap().members.len(), 3);
    let direct = json_of(&world, "/api/direct/flywheel");
    assert!(listed(&direct).contains(&standing), "{direct}");
    // The composer's next reply, with no tag, still leaves the role owing it.
    ok(
        &world,
        &phone,
        &format!("/api/topics/{standing}/reply"),
        json!({"text": "And now?"}),
    );
    let owes = world
        .store
        .topic(standing)
        .unwrap()
        .owes
        .unwrap_or_default();
    assert!(
        owes.split(',').any(|name| name == "flywheel"),
        "owes: {owes}"
    );
}
